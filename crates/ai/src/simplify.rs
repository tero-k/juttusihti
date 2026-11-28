//! "Simplify with AI": one request per run asks the model to merge each group's categories into
//! fewer, broader ones. It is sent the user's category names, article counts and a few publisher
//! terms per category, never article text. The answer is validated by
//! [`juttusihti_core::category_simplify::validated`] against what was sent.

use std::sync::{Arc, Mutex};

use juttusihti_core::budget::{Guard, Limits, Totals};
use juttusihti_core::categories::GroupId;
use juttusihti_core::category_simplify::{RawGroup, SimplifyDraft, SimplifyInput, validated};
use juttusihti_core::pricing::Price;
use juttusihti_core::store::Store;
use serde_json::{Value, json};

use crate::categorize::{Sender, UNTRUSTED, arr, obj, worst_input, wrap};
use crate::{AiError, Client, Request};

const SYSTEM: &str = "You simplify the category list of a news reader. For each listed group, merge its categories \
into as few, broad categories as a reader of that group would scan, never more than the group's \"limit\". Put every \
listed category id of that group in exactly one target's members; a target with one member keeps that category as it \
is. Name each target in the language of the existing names; prefer an existing member's name when it fits. Give one \
short sentence in \"reason\" saying how you grouped them. Answer for every listed group by its ref.";

fn schema() -> Value {
    let (s, i) = (json!({"type": "string"}), json!({"type": "integer"}));
    let target = obj(json!({"name": s, "members": arr(i)}), &["name", "members"]);
    obj(
        json!({"groups": arr(obj(
            json!({"group": s, "reason": s, "targets": arr(target)}),
            &["group", "reason", "targets"],
        ))}),
        &["groups"],
    )
}

fn system() -> String {
    format!("{SYSTEM} {UNTRUSTED}")
}

fn group_ref(group: Option<GroupId>) -> String {
    group.map_or_else(|| "ungrouped".to_string(), |id| format!("id:{id}"))
}

fn message(input: &SimplifyInput) -> String {
    wrap(json!({
        "groups": input.groups.iter().map(|g| json!({
            "ref": group_ref(g.group),
            "name": g.name,
            "limit": g.limit,
            "categories": g.categories.iter().map(|c| json!({
                "id": c.id,
                "name": c.name,
                "articles": c.articles,
                "terms": c.terms,
                "hidden": c.hidden,
            })).collect::<Vec<_>>(),
        })).collect::<Vec<_>>(),
    }))
}

fn output_budget(input: &SimplifyInput) -> u64 {
    let categories: u64 = input.groups.iter().map(|g| g.categories.len() as u64).sum();
    (5_000 + 25 * categories + 120 * input.groups.len() as u64).min(16_000)
}

/// Worst-case input tokens and output limit of the request.
pub fn estimate_tokens(input: &SimplifyInput) -> (u64, u64) {
    (worst_input(&system(), &message(input), &schema()), output_budget(input))
}

pub fn request(model: &str, input: &SimplifyInput) -> Request {
    Request {
        model: model.into(),
        system: system(),
        user: message(input),
        schema_name: "category_simplify".into(),
        schema: schema(),
        max_output_tokens: output_budget(input) as u32,
        reasoning_effort: Some("medium"),
        web_search: None,
        schema_in_prompt: true,
    }
}

fn bad(why: &str) -> AiError {
    AiError::Malformed(format!("category simplify: {why}"))
}

/// Validates a response to [`request`] against what was sent. A group ref that is unknown or was
/// not sent is dropped (the group then keeps every category as it is); non-integer members are
/// ignored. The rest is [`validated`]'s job.
pub fn parse(v: &Value, input: &SimplifyInput) -> Result<SimplifyDraft, AiError> {
    if !v.is_object() {
        return Err(bad("not an object"));
    }
    let groups = v["groups"].as_array().ok_or_else(|| bad("missing groups"))?;
    let raw: Vec<RawGroup> = groups
        .iter()
        .filter_map(|g| {
            let r = g["group"].as_str()?.trim();
            let group = if r == "ungrouped" { None } else { Some(r.strip_prefix("id:")?.trim().parse().ok()?) };
            input.groups.iter().any(|sent| sent.group == group).then_some(())?;
            let targets = g["targets"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|t| {
                    let name = t["name"].as_str().unwrap_or_default().to_string();
                    let members = t["members"].as_array().into_iter().flatten().filter_map(Value::as_i64).collect();
                    (name, members)
                })
                .collect();
            Some(RawGroup { group, reason: g["reason"].as_str().unwrap_or_default().trim().to_string(), targets })
        })
        .collect();
    Ok(validated(input, raw))
}

/// Asks the model to simplify and returns the validated draft. Nothing is sent beyond `limits`;
/// the worst case is reserved before sending and the usage recorded as `categorize`.
pub async fn propose(
    client: &Client,
    model: &str,
    input: &SimplifyInput,
    price: Option<&Price>,
    limits: Limits,
    db: Arc<Mutex<Store>>,
) -> Result<SimplifyDraft, AiError> {
    let mut sender =
        Sender { client, model, price, guard: Guard::new(limits, Totals::default()), db, what: "category simplify" };
    let answer = sender.send(&request(model, input), estimate_tokens(input)).await?;
    parse(&answer, input)
}
