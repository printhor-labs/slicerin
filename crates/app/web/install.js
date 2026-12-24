// Browsers such as Chrome offer to install the page as an app. The app shows a button for it.
window.slicerinInstall = null;
function tellInstall() { dispatchEvent(new Event("slicerin-install")); }
addEventListener("beforeinstallprompt", (event) => {
  event.preventDefault();
  window.slicerinInstall = async () => {
    // The browser accepts each offer only once.
    window.slicerinInstall = null;
    tellInstall();
    await event.prompt();
  };
  tellInstall();
});
addEventListener("appinstalled", () => {
  window.slicerinInstall = null;
  tellInstall();
});
