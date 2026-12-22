# AI setup in tabs: design (short)

## Why

The AI setup screen is one long page: AI defaults, then sign-up steps for OpenAI, Claude, Gemini
and Mistral, then own servers, then fact check. The user said: "there is just too much information
there, need to scroll a lot to find what i need". Goal: find and change a setting without scrolling
or reading past help text meant for first-time setup.

## Approaches considered

- **A. Your setup first, the rest folded away**: one page, chosen service on top, every other
  service a one-line status. Fits one screen.
- **B. Tabs** (picked by the user: "B looks better"): four short tabs.
- **C. Same sections, folded**: today's order, each section collapsed to a summary line. Smallest
  change, but the service in use isn't first.

## Design (B), as shown in the mockups and approved ("looks good lets go")

A row of four tabs under the "AI setup" title. The screen opens on **Use**.

1. **Use**: everything the ✨ AI button uses.
   - Service picker, with a status beside it: "✓ connected" or "not connected". A self-hosted
     server counts as connected when a server is picked.
   - If the picked service isn't connected: a note "<Service> isn't connected yet." with a
     "Connect it" button that switches to the Connect tab and opens that service.
   - For OpenAI: Pay with (three choices, as today) and the Split note.
   - Model: Fast / Quality as plain radio labels ("Fast", "Quality"), with one note line under
     them for the selected tier only (today's recommendation note text).
   - "Or any model" picker with Refresh, and its list note; "Using model …" line as today.
   - For a self-hosted server: Server and Model pickers, as today (`view_server_default`). With no
     server yet, the note points to the Own servers tab with a button to switch there.
   - Per quick run limits.
   - Clickbait check (OpenAI, not on the ChatGPT plan only), as today.
2. **Connect**: one folded row per service: OpenAI, Claude, Gemini, Mistral. Each row shows the
   name and its status ("✓ Signed in with ChatGPT", "✓ Key saved", "Set up"). Clicking the row
   opens or closes it; one open at a time.
   - Open row: key box with Save / Remove (and for OpenAI the ChatGPT sign-in above it, as
     today), the link to the provider's key page, and a "How do I get a key?" fold holding the
     numbered steps.
   - Gemini's privacy note stays visible in the open row (not inside the steps fold): it bears on
     whether to use the key at all. Mistral's plan-allowance note goes in the steps fold.
   - The "Keys stay in your system's secret store…" intro moves to this tab.
3. **Own servers**: today's `servers_setup` view, unchanged.
4. **Fact check**: today's `view_fact_check`, unchanged.

The status line and error/success message (`self.message`) shows above the tabs, on every tab.

## Constraints

- No behaviour changes: same settings, same saving, same messages. Only layout and which text is
  shown when.
- Tab and open-row state is view state only, not saved; reopening the screen starts on Use.
- iced UI; reuse the existing `style` helpers (quiet buttons, notes, cards). Windows and Linux.
- Update docs/guide.md where it says where things are on AI setup, and replace
  docs/screenshots/ai-setup.png (taken from a DB copy; crop personal details).

## Calls I made (correct me)

- Folded rows on Connect, one open at a time; a service with no key is not opened automatically.
- Step-by-step instructions hidden behind "How do I get a key?"; key-page links stay visible.
- Tier notes shown only for the selected tier.
- Tabs reset to Use when the screen is reopened.

## Left to the builder

How tabs are drawn (a row of toggle buttons in the existing style is enough), naming of the new
messages, and test shape (state tests for tab switching, "Connect it" jump and fold toggling).
