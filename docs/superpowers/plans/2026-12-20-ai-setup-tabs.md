# AI Setup in Tabs Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Split the long AI setup screen into four tabs (Use, Connect, Own servers, Fact check) with each service on Connect folded to one line.

**Architecture:** All work is in `crates/app/src/providers.rs` (the AI setup screen). New view state (`tab`, `open`, `steps_open`) and messages drive which part is drawn; the existing section views are reused inside the tabs. Two pure helpers (`is_connected`, `service_status`) decide the status text and are unit tested. `load()` becomes `&mut self` and resets the view state, so reopening starts on Use.

**Tech Stack:** Rust, iced (existing `style` helpers: `style::segmented`, `style::quiet_button`, `style::note`, `style::card`).

**Spec:** `docs/superpowers/specs/2026-12-20-ai-setup-tabs-design.md`

## Global Constraints

- No behaviour changes: same settings, same saving, same messages. Only layout and which text is shown when.
- Tab and open-row state is view state only, not saved; reopening the screen starts on Use.
- Reuse existing `style` helpers; Windows and Linux only.
- The message line (`self.message`) shows above the tabs, on every tab.
- Screenshots come from a DB copy (`JUTTUSIHTI_DATA_DIR`), driven through the app's own window handle only (PrintWindow / PostMessage; never SetCursorPos, mouse_event, SendInput or CopyFromScreen); crop the email and DB path.

## Review Focus

1. Picking a service on Use whose key is missing, then saving the key on Connect: Use must show "✓ connected" without reopening the screen (status comes from `self.status`, refreshed after Save). Test: `status_follows_saved_keys` in Task 1.
2. OpenAI signed in with ChatGPT but no API key counts as connected; API key but signed out also counts. Test: `openai_connected_by_plan_or_key` in Task 1.
3. Own server picked as service: "Connect it" must go to Own servers, not Connect. Test: `connect_it_for_a_server_opens_own_servers` in Task 1.
4. A key-status error from the secret store (`Err(String)`) must show the error on the Connect row, not "Set up". Test: `store_error_shows_on_the_row` in Task 1.
5. Reopening the screen after leaving it on Connect with a row open starts on Use with nothing open. Test: `reopening_starts_on_use` in Task 1.

---

### Task 1: Tab state, messages and connection status

**Files:**
- Modify: `crates/app/src/providers.rs` (State, Msg, `update`, `load`, new helpers, tests module)
- Modify: `crates/app/src/app.rs:1429` (only if the `&mut self` change of `load` needs it; the call site already holds `&mut self`)

**Interfaces:**
- Produces:
  - `pub enum Tab { Use, Connect, Servers, FactCheck }` (`Debug, Clone, Copy, PartialEq, Eq`, default `Use`)
  - State fields `tab: Tab`, `open: Option<Provider>`, `steps_open: bool`
  - `Msg::ShowTab(Tab)`, `Msg::ToggleService(Provider)`, `Msg::ToggleSteps`, `Msg::ConnectIt(Provider)`
  - `fn is_connected(p: Provider, keys: &[(Provider, Result<bool, String>)], signed_in: bool, server: Option<ServerId>) -> bool`
  - `fn service_status(p: Provider, keys: &[(Provider, Result<bool, String>)], signed_in: bool) -> String`
  - `pub fn load(&mut self) -> Cmd<Msg>` (was `&self`)

Behaviour:
- `ShowTab(t)`: `tab = t`.
- `ToggleService(p)`: `open = if open == Some(p) { None } else { Some(p) }`; `steps_open = false` whenever `open` changes.
- `ToggleSteps`: flips `steps_open`.
- `ConnectIt(p)`: for `Provider::OpenaiCompatible` → `tab = Servers`; otherwise `tab = Connect`, `open = Some(p)`, `steps_open = false`.
- `load`: sets `tab = Use`, `open = None`, `steps_open = false`, then the existing batch.
- `is_connected`: OpenAI → key `Ok(true)` or `signed_in`; Anthropic/Gemini/Mistral → key `Ok(true)`; OpenaiCompatible → `server.is_some()`.
- `service_status`: OpenAI signed in → `"✓ Signed in with ChatGPT"`; key `Ok(true)` → `"✓ Key saved"`; key `Err(e)` → `e`; key not yet loaded (absent) → `"…"`; otherwise `"Set up"`.

- [ ] **Step 1: Write the failing tests** (in the existing `tests` module)

```rust
fn keys(v: &[(Provider, Result<bool, String>)]) -> Vec<(Provider, Result<bool, String>)> { v.to_vec() }

#[test]
fn openai_connected_by_plan_or_key() {
    let none = keys(&[(Provider::Openai, Ok(false))]);
    assert!(!is_connected(Provider::Openai, &none, false, None));
    assert!(is_connected(Provider::Openai, &none, true, None));
    assert!(is_connected(Provider::Openai, &keys(&[(Provider::Openai, Ok(true))]), false, None));
    assert_eq!(service_status(Provider::Openai, &none, true), "✓ Signed in with ChatGPT");
}

#[test]
fn status_follows_saved_keys() {
    let k = keys(&[(Provider::Mistral, Ok(false))]);
    assert!(!is_connected(Provider::Mistral, &k, true, None));
    assert_eq!(service_status(Provider::Mistral, &k, false), "Set up");
    let k = keys(&[(Provider::Mistral, Ok(true))]);
    assert!(is_connected(Provider::Mistral, &k, false, None));
    assert_eq!(service_status(Provider::Mistral, &k, false), "✓ Key saved");
    assert_eq!(service_status(Provider::Gemini, &[], false), "…");
}

#[test]
fn store_error_shows_on_the_row() {
    let k = keys(&[(Provider::Anthropic, Err("Secret store locked".into()))]);
    assert_eq!(service_status(Provider::Anthropic, &k, false), "Secret store locked");
    assert!(!is_connected(Provider::Anthropic, &k, false, None));
}

#[test]
fn server_connected_when_picked() {
    assert!(!is_connected(Provider::OpenaiCompatible, &[], false, None));
    assert!(is_connected(Provider::OpenaiCompatible, &[], false, Some(3)));
}

#[tokio::test]
async fn connect_it_opens_that_service() {
    let mut s = State::new(Db::new(Store::open_in_memory().unwrap()));
    assert_eq!(s.tab, Tab::Use);
    let _ = s.update(Msg::ConnectIt(Provider::Gemini));
    assert_eq!((s.tab, s.open, s.steps_open), (Tab::Connect, Some(Provider::Gemini), false));
    let _ = s.update(Msg::ToggleSteps);
    assert!(s.steps_open);
    let _ = s.update(Msg::ToggleService(Provider::Mistral));
    assert_eq!((s.open, s.steps_open), (Some(Provider::Mistral), false));
    let _ = s.update(Msg::ToggleService(Provider::Mistral));
    assert_eq!(s.open, None);
}

#[tokio::test]
async fn connect_it_for_a_server_opens_own_servers() {
    let mut s = State::new(Db::new(Store::open_in_memory().unwrap()));
    let _ = s.update(Msg::ConnectIt(Provider::OpenaiCompatible));
    assert_eq!((s.tab, s.open), (Tab::Servers, None));
}

#[tokio::test]
async fn reopening_starts_on_use() {
    let mut s = State::new(Db::new(Store::open_in_memory().unwrap()));
    let _ = s.update(Msg::ConnectIt(Provider::Anthropic));
    let _ = s.update(Msg::ToggleSteps);
    let _ = s.load();
    assert_eq!((s.tab, s.open, s.steps_open), (Tab::Use, None, false));
}
```

Use the `ServerId` literal type the store defines (adjust `Some(3)` if `ServerId` is a newtype).

- [ ] **Step 2: Run to verify they fail**

Run: `cargo test -p juttusihti --lib providers::tests`
Expected: compile errors (`Tab`, `is_connected`, `service_status`, new `Msg` variants not found).

- [ ] **Step 3: Implement** the enum, fields (initialised in `State::new`), messages, `update` arms, helpers and `load(&mut self)` as specified in Interfaces.

- [ ] **Step 4: Run to verify they pass**

Run: `cargo test -p juttusihti --lib providers::tests`
Expected: all pass.

- [ ] **Step 5: Commit**

```bash
git add crates/app/src/providers.rs crates/app/src/app.rs
git commit -m "AI setup: tab and fold state, connection status"
```

---

### Task 2: Draw the tabs

**Files:**
- Modify: `crates/app/src/providers.rs` (`view`, `view_defaults`, `view_server_default`, new `view_connect` and `view_service`)

**Interfaces:**
- Consumes: everything Task 1 produces.
- Produces: `fn view_connect(&self) -> Element<'_, Msg>`, `fn view_service(&self, p: Provider) -> Element<'_, Msg>` (the open row's body).

Layout:
- `view`: title "AI setup"; then `self.message` if any; then `style::segmented([(Tab::Use, "Use"), (Tab::Connect, "Connect"), (Tab::Servers, "Own servers"), (Tab::FactCheck, "Fact check")], self.tab, Msg::ShowTab)`; then only the selected tab's content, inside the existing `scrollable` with `max_width(760)`. The current "Keys stay in your system's secret store…" `style::intro` moves to the top of the Connect tab.
- **Use** (`view_defaults`, changed):
  - Drop the "AI defaults" heading; keep its "Used by the ✨ AI button…" note as the tab's first line.
  - Provider row: after the pick list, `style::note("✓ connected")` when `is_connected(d.provider, &self.status, signed_in, d.server)`, otherwise `style::note("not connected")`.
  - When not connected and provider is not OpenaiCompatible: a row with `style::note(format!("{} isn't connected yet.", d.provider))` and `style::quiet_button(None, "Connect it", style::quiet, Some(Msg::ConnectIt(d.provider)))`.
  - Tier radios: labels `"Fast"` and `"Quality"`; under them one `style::note` with `recommended(d.provider, d.tier).map_or("", |r| r.note)` (only the selected tier's note). Keep the existing `style::help` tooltip on "Model".
  - `view_server_default` with no servers: replace `"Add a server below first."` with `style::note("No server yet.")` plus `style::quiet_button(None, "Add one", style::quiet, Some(Msg::ShowTab(Tab::Servers)))`.
  - Everything else in `view_defaults` (Pay with, Split note, Or any model, Refresh, list note, Using model, Per quick run, clickbait) unchanged.
- **Connect** (`view_connect`): intro, then for each of `[Openai, Anthropic, Gemini, Mistral]` a `container(...).style(style::card)` holding a full-width row button (quiet style) with `"▸ "`/`"▾ "` + `p.to_string()` on the left and `service_status(...)` on the right, `on_press(Msg::ToggleService(p))`; when `self.open == Some(p)`, `view_service(p)` below it.
- `view_service(p)` holds today's per-provider content, rearranged:
  - OpenAI: ChatGPT block (`view_chatgpt`), heading "Or an OpenAI API key (billed per token)", key row, "Create an OpenAI API key" link. No steps fold (it has none).
  - Claude: key row; links row (Open Claude Console, Open API keys page); `"How do I get a key?"` toggle (`Msg::ToggleSteps`, label prefixed `▸`/`▾`); when `steps_open`: the four steps and the spend-limit tip.
  - Gemini: the privacy card (always visible); key row; links row (AI Studio, terms); steps toggle with the three steps.
  - Mistral: key row; link; steps toggle; when open: the three steps and the `MISTRAL_NOTE` card.
- **Own servers**: `self.servers.view(self.defaults.as_ref()).map(Msg::Servers)`, unchanged.
- **Fact check**: `self.view_fact_check()`; drop its own `style::title("Fact check")` (the tab names it).

- [ ] **Step 1: Write the failing test** — every tab and every open service draws without panicking:

```rust
#[tokio::test]
async fn every_tab_draws() {
    let mut s = State::new(Db::new(Store::open_in_memory().unwrap()));
    s.defaults = Some(AiDefaults::default());
    for t in [Tab::Use, Tab::Connect, Tab::Servers, Tab::FactCheck] {
        let _ = s.update(Msg::ShowTab(t));
        let _ = s.view();
    }
    for p in [Provider::Openai, Provider::Anthropic, Provider::Gemini, Provider::Mistral] {
        let _ = s.update(Msg::ConnectIt(p));
        let _ = s.update(Msg::ToggleSteps);
        let _ = s.view_service(p);
    }
}
```

- [ ] **Step 2: Run to verify it fails**

Run: `cargo test -p juttusihti --lib providers::tests::every_tab_draws`
Expected: compile error (`view_service` not found).

- [ ] **Step 3: Implement** the layout above.

- [ ] **Step 4: Run the screen's tests, the workspace and clippy**

Run: `cargo test --workspace 2>&1 | tail -5` then `cargo clippy --workspace --all-targets -- -D warnings`
Expected: all tests pass; no clippy warnings.

- [ ] **Step 5: Commit**

```bash
git add crates/app/src/providers.rs
git commit -m "AI setup: four tabs, services folded on Connect"
```

---

### Task 3: Guide and screenshot

**Files:**
- Modify: `docs/guide.md` (lines that say where things are on **AI setup**: ~281, ~342, ~363, ~366, ~389, ~409, ~422)
- Modify: `docs/screenshots/ai-setup.png`
- Modify: `CHANGELOG.md` (Unreleased: one line "AI setup is split into tabs: Use, Connect, Own servers and Fact check.")

- [ ] **Step 1:** Update each guide reference to name the tab: e.g. "**AI setup → Fact check**" stays; "Connect a provider on **AI setup**" → "on **AI setup → Connect**"; "Pay with on **AI setup**" → "on **AI setup → Use**"; "Under **Your own servers (OpenAI-compatible)** on **AI setup**" → "On **AI setup → Own servers**"; the model pickers → "**AI setup → Use**".
- [ ] **Step 2:** Build release (stop any test app you started first: it locks the exe), run it against a DB copy, open AI setup on the Use tab, capture with PrintWindow, crop personal details, save as `docs/screenshots/ai-setup.png`.
- [ ] **Step 3:** Verify: `grep -n "AI setup" docs/guide.md` shows every reference naming a tab or the screen as a whole correctly.
- [ ] **Step 4: Commit**

```bash
git add docs/guide.md docs/screenshots/ai-setup.png CHANGELOG.md
git commit -m "Docs: AI setup tabs in the guide"
```
