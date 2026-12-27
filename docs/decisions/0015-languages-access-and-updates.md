# 0015: Languages, accessible version, updates and Printhor

Status: accepted and implemented. Not yet tried by people who use a screen reader.
Date: 2026-12-24.

## Decision

1. **Texts are written in English and translated when they are drawn.** `tr` looks for the text, or for a pattern with gaps (`{}`), in the
   table of the language (`crates/app/src/language/es.rs`). `engine` and AI clients always speak English, so that their answers do not
   depend on the user. A test looks through the source of the interface and fails if a text has no translation.
2. **The page has an accessible version made of HTML elements.** The interface is a canvas, that is a picture, which cannot meet
   [WCAG 2.2](https://www.w3.org/TR/WCAG22/) on level AAA: among others, criterion 1.4.9 does not allow pictures of text. The standard permits a
   [conforming alternate version](https://www.w3.org/TR/WCAG22/#dfn-conforming-alternate-versions). `egui` describes each frame as a tree
   for [AccessKit](https://accesskit.dev); `accessible.rs` turns it into simple elements, and `web/text-view.js` keeps the page equal to them. What the
   reader does goes back to `egui` as an action of AccessKit. So there is one interface, and both versions always have the same functions.
   The link to it is the first thing that the keyboard or a screen reader finds, and is not visible otherwise, by decision of the project owner.
3. **Work is never lost without a question.** While there are parts, photos or a conversation, the browser asks before the page is closed or
   loaded again. The page looks for a newer version and offers to save the work first. `trunk serve` does not load the page again by itself.
4. **Settings are kept under names** in the storage of the browser or of the window, and can be exported and imported as JSON.
5. **Printhor is a dialect of its own**: the commands of Marlin, and cubic splines as `G5` when arcs are on (since
   [0021](0021-bezier-curves-for-printhor.md), with a setting of its own). Printhor spreads the filament
   evenly over the parameter of the curve, so curves are divided until their speed along it is almost constant. The reference is its branch
   `beta/0.2.0`.

## Alternatives

| Alternative | Why not |
|---|---|
| Libraries for translations with files of messages | Each text needs a name, and the source becomes harder to read. Two languages do not need plurals or genders by rule |
| Hidden HTML elements over the canvas | Help screen readers, but not people who need other colours, spacing or large text |
| A second interface in HTML | Two interfaces drift apart |

## Consequences

- A new text needs a line in `es.rs`. A new kind of control needs a role and a name in AccessKit, and `accessible.rs` must know it.
- What only works by pointing at the scene needs another way too. Parts are moved with numbers and turned with buttons, and the arrows, plus
  and minus turn the scene when it has the focus.
- Checks by program (`axe-core` and the Nu HTML checker, in CI) find only a part of the problems. **They do not prove
  conformance**; that needs people, also with screen readers.
- Plans from meshes have no splines, so `G5` only appears in programs with Bézier curves. *Changed by
  [0021](0021-bezier-curves-for-printhor.md).*
