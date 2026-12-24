// Notices that a newer version of the app was published while this page is open, and tells the app
// with the event "slicerin-update". The user decides when to load it.
//
// The page names the program with a hash of its content, so another name is another version.
const NAME = /slicerin-app-[0-9a-f]{8,}/;
const own = document.documentElement.outerHTML.match(NAME)?.[0];
// Someone who builds the app gets new versions often.
const EVERY = (location.hostname === "localhost" || location.hostname === "127.0.0.1" ? 0.25 : 15) * 60 * 1000;

async function check() {
  if (window.slicerinIsOutdated || !own) return;
  try {
    // The address is not one that the service worker keeps, so the answer comes from the server.
    const response = await fetch(`./?version=${Date.now()}`, { cache: "no-store" });
    const found = response.ok && (await response.text()).match(NAME)?.[0];
    if (!found || found === own) return;
    window.slicerinIsOutdated = true;
    dispatchEvent(new Event("slicerin-update"));
  } catch {
    // There is no network now.
  }
}

// Whatever closes or loads the page again, the browser asks first if there is work to lose.
addEventListener("beforeunload", (event) => {
  if (!window.slicerinHasWork) return;
  event.preventDefault();
  // Older browsers need it.
  event.returnValue = true;
});

setInterval(check, EVERY);
addEventListener("online", check);
document.addEventListener("visibilitychange", () => {
  if (document.visibilityState === "visible") check();
});
