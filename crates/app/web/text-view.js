// The accessible version of the page, made of HTML elements instead of a canvas.
//
// The app sends the elements of each frame (`accessible.rs`), and hears what the reader does with
// them. Elements are kept from frame to frame, so that the focus stays where it is.
(() => {
const VIEW = "slicerin.view";
const COLOURS = "slicerin.colours";
const byId = (id) => document.getElementById(id);
const root = document.documentElement;
let act = () => {};
let change = () => {};
let texts = {};
/// What is on the page: key → { kind, box, update }.
let known = new Map();

const read = (key) => { try { return localStorage.getItem(key); } catch { return null; } };
const keep = (key, value) => {
  try { value === null ? localStorage.removeItem(key) : localStorage.setItem(key, value); } catch { /* It is only for this visit. */ }
};

function make(tag, attributes = {}, ...children) {
  const element = document.createElement(tag);
  for (const [name, value] of Object.entries(attributes)) element.setAttribute(name, value);
  element.append(...children);
  return element;
}

function set(element, name, value) {
  if (value === null || value === undefined || value === false) element.removeAttribute(name);
  else if (element.getAttribute(name) !== String(value)) element.setAttribute(name, value);
}

function write(element, text) {
  if (element.textContent !== text) element.textContent = text;
}

// The names of languages are in their own language.
const LANGUAGES = { English: "en", "Español": "es" };

const REGIONS = { banner: "section", navigation: "nav", main: "main", region: "section",
  complementary: "aside", contentinfo: "section" };

/// A description that belongs to a control and is visible.
function describe(box, control, key) {
  const note = make("p", { id: `d${key}`, class: "note" });
  return (text) => {
    write(note, text);
    if (text && !note.isConnected) box.append(note);
    if (!text) note.remove();
    set(control, "aria-describedby", text && note.id);
  };
}

/// Makes an element, and returns how to change it.
function build({ kind, key, role, is_long: isLong, is_secret: isSecret, level }) {
  if (kind === "region") {
    const box = make(REGIONS[role]);
    const title = make("h2");
    const content = make("div", { class: "content" });
    if (role !== "banner" && role !== "navigation") box.append(title);
    box.append(content);
    return { box, update({ text, children }) {
      write(title, text);
      set(box, "aria-label", text);
      if (role === "main") document.title = `${text} – Slicerin`;
      fill(content, children, { isNavigation: role === "navigation" });
    } };
  }
  if (kind === "section") {
    const box = make("section");
    return { box, update: ({ children }) => {
      const heading = children.find((child) => child.kind === "heading");
      set(box, "aria-label", heading?.text);
      fill(box, children);
    } };
  }
  if (kind === "group") {
    const box = make("div", { class: "group" });
    return { box, update: ({ children }) => fill(box, children) };
  }
  if (kind === "list") {
    const box = make("div", { class: "group list", role: "group" });
    return { box, update: ({ children }) => fill(box, children) };
  }
  if (kind === "dialog") {
    const box = make("div", { role: "dialog", tabindex: "-1", class: "dialog" });
    return { box, isNew: true, update({ is_modal: isModal, children }) {
      set(box, "aria-modal", isModal ? "true" : null);
      const heading = children.find((child) => child.kind === "heading" || child.kind === "text");
      set(box, "aria-label", heading?.text);
      // It is not inside a part of the page, which would have the level above.
      fill(box, children.map((child) => ({ level: "h2", ...child })));
    } };
  }
  if (kind === "heading") {
    const box = make(level ?? "h3");
    return { box, update: ({ text }) => write(box, text) };
  }
  if (kind === "text") {
    const box = make("p");
    return { box, update: ({ text }) => write(box, text) };
  }
  if (kind === "image") {
    // What a picture shows, in words.
    const box = make("p");
    return { box, update: ({ text, description }) => write(box, description ? `${text}: ${description}` : text) };
  }
  if (kind === "progress") {
    const bar = make("progress", { max: "1" });
    const label = make("span");
    const box = make("p", {}, bar, " ", label);
    return { box, update({ text, value }) {
      set(bar, "value", value ?? Number.parseFloat(text) / 100);
      set(bar, "aria-label", text || "…");
      write(label, text);
    } };
  }
  const box = make("div", { class: "control" });
  if (kind === "button" || kind === "choice") {
    const button = make("button", { type: "button" });
    box.append(button);
    button.addEventListener("click", () => act(key));
    const note = describe(box, button, key);
    return { box, update({ text, value, description, is_chosen: isChosen, is_open: isOpen, is_disabled: isDisabled }, { isNavigation }) {
      write(button, kind === "choice" ? `${text.replace(/:$/, "")}: ${value}` : text);
      set(button, "lang", LANGUAGES[text]);
      button.disabled = isDisabled;
      if (isNavigation) set(button, "aria-current", isChosen ? "step" : null);
      else set(button, "aria-pressed", isChosen === null ? null : isChosen);
      if (kind === "choice") set(button, "aria-expanded", isOpen);
      note(description);
    } };
  }
  if (kind === "link") {
    // The app knows the address and opens it in a tab.
    const link = make("a", { href: "#", role: "link" });
    box.append(link);
    link.addEventListener("click", (event) => { event.preventDefault(); act(key); });
    return { box, update: ({ text }) => write(link, `${text} (${texts.new_tab ?? "opens in a new tab"})`) };
  }
  const control = make(isLong ? "textarea" : "input", { id: `c${key}` });
  const label = make("label", { for: control.id });
  const note = describe(box, control, key);
  if (kind === "check_box") {
    control.type = "checkbox";
    box.classList.add("check");
    box.append(control, label);
    control.addEventListener("click", () => act(key));
    return { box, update({ text, is_on: isOn, description, is_disabled: isDisabled }) {
      write(label, text);
      control.checked = isOn;
      control.disabled = isDisabled;
      note(description);
    } };
  }
  box.append(label, control);
  if (kind === "number") {
    control.type = "number";
    control.step = "any";
    control.addEventListener("change", () => {
      if (Number.isFinite(control.valueAsNumber)) act(key, control.valueAsNumber);
    });
    let last;
    return { box, update({ text, value, min, max, unit, description, is_disabled: isDisabled }) {
      write(label, unit ? `${text} (${unit})` : text);
      // The app does not limit what is outside; it says what is wrong.
      set(control, "min", min);
      set(control, "max", max);
      control.disabled = isDisabled;
      const shown = String(Number(value.toPrecision(7)));
      // What is being written stays, unless the app has another value.
      if (shown !== last) control.value = shown;
      last = shown;
      note(description);
    } };
  }
  if (isSecret) set(control, "type", "password");
  set(control, "autocomplete", "off");
  control.addEventListener("input", () => act(key, control.value));
  return { box, update({ text, value, description, is_disabled: isDisabled }) {
    write(label, text);
    control.disabled = isDisabled;
    // The app only knows a secret as dots. An empty one was used.
    const isBusy = document.activeElement === control && value !== "";
    if (!isBusy && (!isSecret || value === "")) control.value = value;
    note(description);
  } };
}

/// Puts these elements into a box, and changes only what is different.
function fill(box, elements, context = {}) {
  const boxes = elements.map((element) => {
    const id = `${element.key} ${element.kind} ${element.role ?? ""}`;
    let one = known.get(id);
    if (!one) {
      one = build(element);
      known.set(id, one);
    }
    one.isSeen = true;
    one.update(element, context);
    return one.box;
  });
  const wanted = new Set(boxes);
  for (const child of [...box.children]) if (!wanted.has(child)) child.remove();
  boxes.forEach((child, i) => {
    if (box.children[i] !== child) box.insertBefore(child, box.children[i] ?? null);
  });
}

function draw(json) {
  const elements = JSON.parse(json);
  const before = document.activeElement;
  for (const one of known.values()) one.isSeen = false;
  fill(byId("interface"), elements);
  for (const [id, one] of known) if (!one.isSeen) known.delete(id);
  const modal = [...known.values()].findLast(({ box }) => box.getAttribute("aria-modal"));
  for (const child of byId("interface").children) child.inert = Boolean(modal) && child !== modal.box;
  for (const one of known.values()) {
    if (!one.isNew) continue;
    one.isNew = false;
    opener = before;
    one.box.focus();
  }
  // What had the focus is gone with its window.
  if (document.activeElement === document.body && before !== document.body && !before?.isConnected) {
    (opener?.isConnected ? opener : byId("text-title")).focus();
  }
}
let opener;

function colour() {
  let colours = {};
  try { colours = JSON.parse(read(COLOURS)) ?? {}; } catch { /* They are damaged, so they are not used. */ }
  const style = byId("text").style;
  for (const name of ["ink", "paper"]) {
    if (/^#[0-9a-f]{6}$/i.test(colours[name] ?? "")) {
      style.setProperty(`--${name}`, colours[name]);
      byId(name).value = colours[name];
    } else {
      style.removeProperty(`--${name}`);
      byId(name).value = byId(name).defaultValue;
    }
  }
  byId("text").classList.toggle("own-colours", Boolean(colours.ink || colours.paper));
}

window.slicerinTextView = {
  start(onAct, onChange) {
    act = (key, value) => onAct(key, value);
    change = onChange;
    change(root.dataset.view === "text");
  },
  draw,
  translate(json) {
    const { texts: all, glossary } = JSON.parse(json);
    texts = all;
    for (const element of document.querySelectorAll("[data-text]")) write(element, texts[element.dataset.text]);
    const list = byId("glossary");
    list.replaceChildren(...glossary.flatMap(([word, meaning]) => [make("dt", {}, word), make("dd", {}, meaning)]));
  },
  show(isText) {
    root.dataset.view = isText ? "text" : "drawn";
    keep(VIEW, root.dataset.view);
    byId("text").hidden = !isText;
    byId("drawn").inert = isText;
    byId("to-text").hidden = isText;
    if (!isText) document.title = "Slicerin";
    change(isText);
    (isText ? byId("text-title") : byId("app")).focus();
  },
  leaveCanvas: () => byId("to-text").focus(),
};
// The hidden field with which the canvas reads text needs an id and a name, for the browser and for
// assistive technologies. It gets them as soon as it exists: Chrome may look at it before the app starts.
new MutationObserver((_, observer) => {
  const field = byId("drawn").querySelector("input");
  if (!field) return;
  observer.disconnect();
  field.id = "typed";
  field.setAttribute("aria-label", "Slicerin");
}).observe(byId("drawn"), { childList: true });
byId("to-text").addEventListener("click", (event) => { event.preventDefault(); slicerinTextView.show(true); });
byId("to-drawn").addEventListener("click", (event) => { event.preventDefault(); slicerinTextView.show(false); });
for (const name of ["ink", "paper"]) {
  byId(name).addEventListener("change", () => {
    keep(COLOURS, JSON.stringify({ ink: byId("ink").value, paper: byId("paper").value }));
    colour();
  });
}
byId("reset-colours").addEventListener("click", () => { keep(COLOURS, null); colour(); });
colour();
})();
