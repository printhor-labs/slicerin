// The picture of a camera inside the page, so that photos can be taken without leaving it:
// https://developer.mozilla.org/en-US/docs/Web/API/MediaDevices/getUserMedia
// Browsers only allow it on pages with HTTPS and on this computer.
(() => {
let stream = null;
let video = null;
// Tells whether an answer that comes late is still wanted.
let turn = 0;
const canvas = document.createElement("canvas");
const context = canvas.getContext("2d", { willReadFrequently: true });

function stop() {
  turn += 1;
  stream?.getTracks().forEach((track) => track.stop());
  video?.remove();
  stream = video = null;
}

async function start(failed) {
  stop();
  const mine = turn;
  try {
    const opened = await navigator.mediaDevices.getUserMedia({
      audio: false,
      video: { facingMode: { ideal: "environment" }, width: { ideal: 2560 }, height: { ideal: 1920 } },
    });
    if (mine !== turn) {
      opened.getTracks().forEach((track) => track.stop());
      return;
    }
    stream = opened;
    // For example when another program takes the camera.
    for (const track of stream.getTracks()) track.addEventListener("ended", () => {
      if (mine !== turn) return;
      stop();
      failed("ended");
    });
    video = document.createElement("video");
    video.muted = video.playsInline = true;
    video.setAttribute("aria-hidden", "true");
    // The canvas shows it. Phones only play what belongs to the page.
    video.style.cssText = "position:fixed;top:0;left:0;width:1px;height:1px;opacity:0;pointer-events:none";
    video.srcObject = stream;
    document.body.append(video);
    await video.play();
  } catch (error) {
    if (mine !== turn) return;
    stop();
    failed(error?.name ?? "");
  }
}

// What it shows now, or null if there is nothing yet.
function frame(longest) {
  if (!video || video.readyState < HTMLMediaElement.HAVE_CURRENT_DATA || !video.videoWidth) return null;
  const share = Math.min(1, longest / Math.max(video.videoWidth, video.videoHeight));
  const [width, height] = [video.videoWidth, video.videoHeight].map((side) => Math.round(side * share));
  if (canvas.width !== width || canvas.height !== height) Object.assign(canvas, { width, height });
  context.drawImage(video, 0, 0, width, height);
  return context.getImageData(0, 0, width, height);
}

// A photo as a JPEG file, with all pixels.
async function shoot() {
  if (!video?.videoWidth) throw new Error("the camera is off");
  const all = document.createElement("canvas");
  Object.assign(all, { width: video.videoWidth, height: video.videoHeight });
  all.getContext("2d").drawImage(video, 0, 0);
  const blob = await new Promise((done) => all.toBlob(done, "image/jpeg", 0.93));
  return blob.arrayBuffer();
}

// A phone stops the picture while the page is hidden.
document.addEventListener("visibilitychange", () => {
  if (document.visibilityState === "visible") video?.play().catch(() => {});
});

window.slicerinCamera = {
  can: () => isSecureContext && Boolean(navigator.mediaDevices?.getUserMedia),
  start, stop, frame, shoot,
};
})();
