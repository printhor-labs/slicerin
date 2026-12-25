// What only phones and tablets need.
(() => {
// While something is calculated the screen stays on, because a phone that sleeps stops the page:
// https://developer.mozilla.org/en-US/docs/Web/API/Screen_Wake_Lock_API
let isBusy = false;
let lock = null;
async function hold() {
  if (!("wakeLock" in navigator) || lock || !isBusy || document.visibilityState !== "visible") return;
  try {
    const held = await navigator.wakeLock.request("screen");
    // The browser releases it when the page is hidden.
    held.addEventListener("release", () => { if (lock === held) lock = null; });
    lock = held;
    if (!isBusy) await held.release();
  } catch { /* For example to save the battery. The calculation goes on. */ }
}
window.slicerinKeepAwake = (busy) => {
  isBusy = busy;
  if (busy) hold();
  else lock?.release();
};
document.addEventListener("visibilitychange", hold);

// The keyboard of an iPhone covers the page without making it smaller, so the canvas follows what
// is visible: https://developer.mozilla.org/en-US/docs/Web/API/VisualViewport
const visible = window.visualViewport;
function follow() {
  const drawn = document.getElementById("drawn").style;
  const hidden = innerHeight - visible.height;
  // Who enlarges the page with two fingers only wants to see it larger.
  const isKeyboard = visible.scale < 1.01 && hidden > 100;
  drawn.bottom = isKeyboard ? "auto" : "";
  drawn.height = isKeyboard ? `${visible.height}px` : "";
  drawn.top = isKeyboard ? `${visible.offsetTop}px` : "";
}
visible?.addEventListener("resize", follow);
visible?.addEventListener("scroll", follow);
})();
