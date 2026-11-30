//! The AI's merges in "Compare with AI": your categories and the group fill as they would be once
//! the accepted merges ran, so the comparison rows and the full check see the room they make.

use std::collections::BTreeSet;

use crate::categories::CategoryId;
use crate::category_compare::{AiMerge, Choice, CompareDraft, Mine, Pairing, Rows, rows};
use crate::category_limits::{Detail, Fill};
use crate::normalize::normalize_text;

/// The draft, your categories and the fill after the accepted merges.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MergedView {
    /// The draft with pairings to a merged-away category pointing at the kept one, and only the
    /// merges that were applied in `proposal.merges`.
    pub draft: CompareDraft,
    pub mine: Vec<Mine>,
    pub fill: Fill,
}

/// The name a merge gives: the edited name, else the AI's, else the kept category's.
pub fn merge_name(draft: &CompareDraft, merge: &AiMerge, mine: &[Mine]) -> String {
    // A name without letters or digits could not be saved: it counts as none.
    let usable = |n: &&str| !normalize_text(n).is_empty();
    let edited = draft.merges.get(&merge.temp).and_then(|e| e.name.as_deref()).map(str::trim);
    edited
        .filter(usable)
        .or(Some(merge.name.trim()).filter(usable))
        .map(str::to_string)
        .or_else(|| mine.iter().find(|m| m.id == merge.kept).map(|m| m.name.clone()))
        .unwrap_or_default()
}

/// Whether a merge can run on `mine`: two or more distinct members, all there, in one group,
/// with `kept` among them.
pub fn mergeable(merge: &AiMerge, mine: &[Mine]) -> bool {
    let members: BTreeSet<_> = merge.members.iter().copied().collect();
    if members.len() < 2 || !members.contains(&merge.kept) {
        return false;
    }
    let groups: Option<BTreeSet<_>> =
        members.iter().map(|id| mine.iter().find(|m| m.id == *id).map(|m| m.group_id)).collect();
    groups.is_some_and(|g| g.len() == 1)
}

/// `merge` with the user's edited members, if any. The AI's kept category stays kept while it
/// is a member; otherwise the member with the most terms is (ties: the lowest id).
pub fn effective_merge(draft: &CompareDraft, merge: &AiMerge, mine: &[Mine]) -> AiMerge {
    let Some(edited) = draft.merges.get(&merge.temp).and_then(|e| e.members.as_ref()) else {
        return merge.clone();
    };
    let mut members = Vec::new();
    for id in edited {
        if !members.contains(id) {
            members.push(*id);
        }
    }
    let terms = |id: &CategoryId| mine.iter().find(|m| m.id == *id).map_or(0, |m| m.terms.len());
    let kept = if members.contains(&merge.kept) {
        merge.kept
    } else {
        members.iter().copied().max_by_key(|id| (terms(id), std::cmp::Reverse(*id))).unwrap_or(merge.kept)
    };
    AiMerge { temp: merge.temp, name: merge.name.clone(), kept, members }
}

/// Every merge of `draft` with the user's edited members.
pub fn effective_merges(draft: &CompareDraft, mine: &[Mine]) -> Vec<AiMerge> {
    draft.proposal.merges.iter().map(|m| effective_merge(draft, m, mine)).collect()
}

/// The categories that can join merge `temp`: yours in its group, not in it already and not
/// in another merge that is not skipped.
pub fn addable(draft: &CompareDraft, temp: u32, mine: &[Mine]) -> Vec<CategoryId> {
    let merges = effective_merges(draft, mine);
    let Some(merge) = merges.iter().find(|m| m.temp == temp) else { return Vec::new() };
    let Some(group) = mine.iter().find(|m| m.id == merge.kept).map(|m| m.group_id) else { return Vec::new() };
    let skipped = |m: &AiMerge| draft.merges.get(&m.temp).is_some_and(|e| e.skip);
    let held: BTreeSet<CategoryId> =
        merges.iter().filter(|m| m.temp == temp || !skipped(m)).flat_map(|m| m.members.iter().copied()).collect();
    mine.iter().filter(|m| m.group_id == group && !held.contains(&m.id)).map(|m| m.id).collect()
}

pub fn merged_view(draft: &CompareDraft, mine: &[Mine], fill: &Fill) -> MergedView {
    let mut out_mine: Vec<Mine> = mine.to_vec();
    let mut out_fill = fill.clone();
    let mut applied = Vec::new();
    let mut used = BTreeSet::new();
    for merge in &effective_merges(draft, mine) {
        let skipped = draft.merges.get(&merge.temp).is_some_and(|e| e.skip);
        if skipped || !mergeable(merge, &out_mine) || merge.members.iter().any(|m| used.contains(m)) {
            continue;
        }
        let name = merge_name(draft, merge, &out_mine);
        let members: BTreeSet<_> = merge.members.iter().copied().collect();
        used.extend(members.iter().copied());
        let gone: Vec<Mine> =
            out_mine.iter().filter(|m| members.contains(&m.id) && m.id != merge.kept).cloned().collect();
        out_mine.retain(|m| !(members.contains(&m.id) && m.id != merge.kept));
        let kept = out_mine.iter_mut().find(|m| m.id == merge.kept).expect("mergeable checked kept");
        kept.name = name;
        for g in &gone {
            kept.terms.extend(g.terms.iter().copied());
            kept.hidden &= g.hidden;
        }
        let group = kept.group_id;
        let fewer = gone.len();
        match group {
            Some(g) => {
                if let Some(f) = out_fill.groups.get_mut(&g) {
                    f.count = f.count.saturating_sub(fewer);
                }
            }
            None => out_fill.ungrouped.count = out_fill.ungrouped.count.saturating_sub(fewer),
        }
        applied.push((merge.clone(), members));
    }
    let mut out_draft = draft.clone();
    out_draft.proposal.merges = applied.iter().map(|(m, _)| m.clone()).collect();
    // Pairings to a merged category go to the kept one. Only the first (in the AI's order) can
    // pair with it; the others become new categories, skipped unless the user adds them.
    // A pairing straight to a kept category holds it before any redirected one.
    let mut claimed: BTreeSet<_> = out_draft
        .edits
        .values()
        .filter_map(|e| match e.pairing {
            Pairing::With(id) if applied.iter().any(|(m, _)| m.kept == id) => Some(id),
            _ => None,
        })
        .collect();
    for edit in out_draft.edits.values_mut() {
        if let Pairing::With(id) = edit.pairing
            && id_redirects(id, &applied)
            && let Some((m, _)) = applied.iter().find(|(_, members)| members.contains(&id))
        {
            if claimed.insert(m.kept) {
                edit.pairing = Pairing::With(m.kept);
            } else {
                edit.pairing = Pairing::None;
                // The user's own Add (or Skip) on the new row stands.
                if !matches!(edit.choice, Some(Choice::Add | Choice::Skip)) {
                    edit.choice = Some(Choice::Skip);
                }
            }
        }
    }
    MergedView { draft: out_draft, mine: out_mine, fill: out_fill }
}

/// Whether a pairing to `id` must move: `id` is a merged-away member, not a kept category.
fn id_redirects(id: CategoryId, applied: &[(AiMerge, BTreeSet<CategoryId>)]) -> bool {
    applied.iter().any(|(m, members)| members.contains(&id) && m.kept != id)
}

/// The merged view and its rows. A merge's name also counts as taken when a category outside
/// the merge holds it now, even if another merge renames or removes that category: Apply runs
/// the merges one by one, so the name is still taken when this merge renames its kept one.
pub fn merged_rows(draft: &CompareDraft, mine: &[Mine], fill: &Fill, detail: Detail) -> (MergedView, Rows) {
    let v = merged_view(draft, mine, fill);
    let mut r = rows(&v.draft, &v.mine, &v.fill, detail);
    for merge in &v.draft.proposal.merges {
        let name = normalize_text(&merge_name(&v.draft, merge, mine));
        if mine.iter().any(|m| !merge.members.contains(&m.id) && normalize_text(&m.name) == name) {
            r.merge_name_taken.insert(merge.temp);
        }
    }
    (v, r)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::category_compare::{AiCategory, AiProposal, Choice, GroupRef, MergeEdit, Row, RowEdit, rows};
    use crate::category_limits::{Detail, GroupFill};

    fn mine(id: i64, name: &str, terms: &[i64]) -> Mine {
        Mine { id, name: name.into(), group_id: Some(1), hidden: false, terms: terms.to_vec() }
    }

    /// Group 1 is full (3 of 3) with A(10), B(11), C(12); AI merges A+B into "AB" and adds D there.
    fn setup() -> (CompareDraft, Vec<Mine>, Fill) {
        let mut fill = Fill::empty(Detail::Detailed);
        fill.groups.insert(1, GroupFill { count: 3, limit: 3, own_limit: Some(3) });
        let mine = vec![mine(10, "A", &[1]), mine(11, "B", &[2]), mine(12, "C", &[3])];
        let d =
            AiCategory { temp: 1, name: "D".into(), group: Some(GroupRef::Existing(1)), terms: vec![4], into: None };
        let merge = AiMerge { temp: 1, name: "AB".into(), kept: 10, members: vec![10, 11] };
        let draft = CompareDraft {
            proposal: AiProposal { categories: vec![d], merges: vec![merge], ..Default::default() },
            ..Default::default()
        };
        (draft, mine, fill)
    }

    fn rows_of(v: &MergedView) -> crate::category_compare::Rows {
        rows(&v.draft, &v.mine, &v.fill, Detail::Detailed)
    }

    #[test]
    fn an_accepted_merge_makes_room() {
        let (draft, mine, fill) = setup();
        let v = merged_view(&draft, &mine, &fill);
        assert!(rows_of(&v).full.is_empty());
        assert_eq!(v.mine.len(), 2);
        let ab = v.mine.iter().find(|m| m.id == 10).unwrap();
        assert_eq!((ab.name.as_str(), ab.terms.clone()), ("AB", vec![1, 2]));
        assert_eq!(v.fill.of(Some(1)).count, 2);
    }

    #[test]
    fn skipping_the_merge_brings_back_full() {
        let (mut draft, mine, fill) = setup();
        draft.merges.insert(1, MergeEdit { skip: true, ..MergeEdit::default() });
        let v = merged_view(&draft, &mine, &fill);
        assert!(rows_of(&v).full.contains_key(&1));
        assert!(v.draft.proposal.merges.is_empty());
    }

    #[test]
    fn a_pairing_to_a_merged_member_follows_the_kept() {
        let (mut draft, mine, fill) = setup();
        draft
            .edits
            .insert(1, RowEdit { pairing: Pairing::With(11), choice: Some(Choice::Yours), ..RowEdit::default() });
        let v = merged_view(&draft, &mine, &fill);
        let r = rows_of(&v);
        assert!(r.rows.iter().any(|row| matches!(row, Row::Pair { ai: 1, mine: 10, .. })), "{:?}", r.rows);
    }

    #[test]
    fn a_merge_name_taken_by_another_category_is_flagged() {
        let (mut draft, mine, fill) = setup();
        draft.merges.insert(1, MergeEdit { name: Some(" c ".into()), ..MergeEdit::default() });
        let v = merged_view(&draft, &mine, &fill);
        assert_eq!(rows_of(&v).merge_name_taken, BTreeSet::from([1]));
    }

    #[test]
    fn two_merges_with_one_name_flag_the_later() {
        let (mut draft, mut mine, mut fill) = setup();
        mine.push(Mine { id: 13, name: "E".into(), group_id: Some(1), hidden: false, terms: vec![] });
        mine.push(Mine { id: 14, name: "F".into(), group_id: Some(1), hidden: false, terms: vec![] });
        fill.groups.get_mut(&1).unwrap().count = 5;
        draft.proposal.merges.push(AiMerge { temp: 2, name: "ab".into(), kept: 13, members: vec![13, 14] });
        let v = merged_view(&draft, &mine, &fill);
        assert_eq!(rows_of(&v).merge_name_taken, BTreeSet::from([2]));
    }

    #[test]
    fn a_merge_with_a_missing_member_is_left_out() {
        let (mut draft, mine, fill) = setup();
        draft.proposal.merges[0].members = vec![10, 99];
        let v = merged_view(&draft, &mine, &fill);
        assert_eq!((v.mine, v.fill), (mine, fill));
    }

    #[test]
    fn a_merge_across_groups_is_left_out() {
        let (draft, mut mine, fill) = setup();
        mine[1].group_id = None;
        assert_eq!(merged_view(&draft, &mine, &fill).mine.len(), 3);
    }

    #[test]
    fn an_empty_name_falls_back_to_the_kept() {
        let (mut draft, mine, _) = setup();
        draft.proposal.merges[0].name = " ".into();
        assert_eq!(merge_name(&draft, &draft.proposal.merges[0], &mine), "A");
    }
    #[test]
    fn two_intos_landing_in_one_merge_keep_the_first_and_skip_the_rest() {
        let (mut draft, mine, fill) = setup();
        draft.proposal.categories.push(AiCategory {
            temp: 2,
            name: "B2".into(),
            group: None,
            terms: vec![],
            into: None,
        });
        let yours = |id| RowEdit { pairing: Pairing::With(id), choice: Some(Choice::Yours), ..RowEdit::default() };
        draft.edits.insert(1, yours(10));
        draft.edits.insert(2, yours(11));
        let v = merged_view(&draft, &mine, &fill);
        let r = rows_of(&v);
        assert!(r.rows.iter().any(|row| matches!(row, Row::Pair { ai: 1, mine: 10, .. })), "{:?}", r.rows);
        assert!(r.rows.contains(&Row::New { ai: 2, choice: Choice::Skip }), "{:?}", r.rows);
        assert!(r.full.is_empty());
        // Choosing Add on that row sticks (and the group is full again).
        draft.edits.get_mut(&2).unwrap().choice = Some(Choice::Add);
        let r = rows_of(&merged_view(&draft, &mine, &fill));
        assert!(r.rows.contains(&Row::New { ai: 2, choice: Choice::Add }), "{:?}", r.rows);
    }

    #[test]
    fn a_direct_pairing_to_the_kept_wins_over_a_redirected_one() {
        let (mut draft, mine, fill) = setup();
        draft.proposal.categories.push(AiCategory {
            temp: 2,
            name: "A2".into(),
            group: None,
            terms: vec![],
            into: None,
        });
        let yours = |id| RowEdit { pairing: Pairing::With(id), choice: Some(Choice::Yours), ..RowEdit::default() };
        draft.edits.insert(1, yours(11));
        draft.edits.insert(2, yours(10));
        let r = rows_of(&merged_view(&draft, &mine, &fill));
        assert!(r.rows.iter().any(|row| matches!(row, Row::Pair { ai: 2, mine: 10, .. })), "{:?}", r.rows);
        assert!(r.rows.contains(&Row::New { ai: 1, choice: Choice::Skip }), "{:?}", r.rows);
    }

    #[test]
    fn a_merge_name_held_now_by_a_category_another_merge_changes_is_flagged() {
        let (mut draft, mut mine, mut fill) = setup();
        mine.push(Mine { id: 13, name: "D".into(), group_id: Some(1), hidden: false, terms: vec![] });
        fill.groups.get_mut(&1).unwrap().count = 4;
        // Merge 1 renames A to "C" while C still holds it; merge 2 renames C to "CD".
        draft.proposal.merges[0].name = "C".into();
        draft.proposal.merges.push(AiMerge { temp: 2, name: "CD".into(), kept: 12, members: vec![12, 13] });
        let (_, r) = merged_rows(&draft, &mine, &fill, Detail::Detailed);
        assert_eq!(r.merge_name_taken, BTreeSet::from([1]));
        // Merge 1 named "D", a member merge 2 removes.
        draft.proposal.merges[0].name = "D".into();
        let (_, r) = merged_rows(&draft, &mine, &fill, Detail::Detailed);
        assert_eq!(r.merge_name_taken, BTreeSet::from([1]));
    }

    fn members(draft: &mut CompareDraft, ids: &[CategoryId]) {
        draft.merges.entry(1).or_default().members = Some(ids.to_vec());
    }

    #[test]
    fn edited_members_replace_the_ais() {
        let (mut draft, mine, fill) = setup();
        members(&mut draft, &[10, 12]);
        let v = merged_view(&draft, &mine, &fill);
        let ids: Vec<_> = v.mine.iter().map(|m| m.id).collect();
        assert_eq!(ids, vec![10, 11]);
        let ab = v.mine.iter().find(|m| m.id == 10).unwrap();
        assert_eq!((ab.name.as_str(), ab.terms.clone()), ("AB", vec![1, 3]));
        assert_eq!(v.draft.proposal.merges[0].members, vec![10, 12]);
    }

    #[test]
    fn without_the_ais_kept_the_member_with_most_terms_is_kept() {
        let (mut draft, mut mine, _) = setup();
        mine[2].terms = vec![3, 5];
        members(&mut draft, &[11, 12]);
        assert_eq!(effective_merges(&draft, &mine)[0].kept, 12);
        // Ties: the lowest id.
        mine[2].terms = vec![3];
        assert_eq!(effective_merges(&draft, &mine)[0].kept, 11);
        // The AI's kept stays kept while it is a member, even with fewer terms.
        mine[2].terms = vec![3, 5];
        members(&mut draft, &[10, 11, 12]);
        assert_eq!(effective_merges(&draft, &mine)[0].kept, 10);
    }

    #[test]
    fn addable_lists_the_groups_other_categories_not_in_a_merge() {
        let (mut draft, mut mine, _) = setup();
        mine.push(Mine { id: 13, name: "D".into(), group_id: Some(1), hidden: false, terms: vec![] });
        mine.push(Mine { id: 14, name: "E".into(), group_id: None, hidden: false, terms: vec![] });
        assert_eq!(addable(&draft, 1, &mine), vec![12, 13]);
        draft.proposal.merges.push(AiMerge { temp: 2, name: "CD".into(), kept: 12, members: vec![12, 13] });
        assert_eq!(addable(&draft, 1, &mine), Vec::<CategoryId>::new());
        // A skipped merge holds nothing.
        draft.merges.insert(2, MergeEdit { skip: true, ..MergeEdit::default() });
        assert_eq!(addable(&draft, 1, &mine), vec![12, 13]);
        assert_eq!(addable(&draft, 9, &mine), Vec::<CategoryId>::new(), "no such merge");
    }

    #[test]
    fn a_merge_edit_saved_before_members_reads() {
        let e: MergeEdit = serde_json::from_str(r#"{"skip":true,"name":"x"}"#).unwrap();
        assert_eq!(e, MergeEdit { skip: true, name: Some("x".into()), members: None });
    }

    #[test]
    fn a_name_without_letters_falls_back() {
        let (mut draft, mine, _) = setup();
        draft.merges.insert(1, MergeEdit { name: Some("!!!".into()), ..MergeEdit::default() });
        assert_eq!(merge_name(&draft, &draft.proposal.merges[0], &mine), "AB");
        draft.proposal.merges[0].name = "—".into();
        assert_eq!(merge_name(&draft, &draft.proposal.merges[0], &mine), "A");
    }
}
