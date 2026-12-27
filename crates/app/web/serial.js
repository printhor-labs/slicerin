// A printer at a USB port: https://developer.mozilla.org/en-US/docs/Web/API/Web_Serial_API
// Only some browsers on computers have it, on pages with HTTPS and on this computer. What the bytes
// mean is decided by the program.
(() => {
// Many boards start again when the port opens, and are not listening until then.
const STARTING = 2500;
// How often the program may ask the machine where it is.
const TICK = 250;
let port = null;
let reader = null;
// Ends when nobody reads the port any more. Only then it can be closed.
let reading = Promise.resolve();
let writing = Promise.resolve();
// Tells whether something that comes late still belongs to this connection.
let turn = 0;
let clock = 0;

async function release(old, oldReader, before, read) {
  // The last bytes, such as those that turn off the heaters, go first.
  await before.catch(() => {});
  await oldReader?.cancel().catch(() => {});
  await read;
  await old?.close().catch((error) => console.warn("the port cannot be closed:", error));
}

function close() {
  turn += 1;
  clearInterval(clock);
  const closed = release(port, reader, writing, reading);
  port = reader = null;
  reading = Promise.resolve();
  writing = closed;
}

// Calls `heard` with the bytes of the printer, once with `null` when it had the time to start, and from
// then on regularly with `true`, because time passes.
// Calls `ended` with the reason if the connection cannot begin or ends by itself.
async function open(baudRate, heard, ended) {
  close();
  const mine = turn;
  const before = writing;
  let chosen;
  try {
    // First of all, because the browser only allows it just after the user pressed something.
    chosen = await navigator.serial.requestPort();
    await before;
    await chosen.open({ baudRate });
  } catch (error) {
    if (mine === turn) ended(error?.name ?? "");
    return;
  }
  if (mine !== turn) {
    await chosen.close().catch(() => {});
    return;
  }
  port = chosen;
  setTimeout(() => {
    if (mine !== turn) return;
    heard(null);
    clock = setInterval(() => heard(true), TICK);
  }, STARTING);
  reading = read(chosen, mine, heard);
  await reading;
  if (mine !== turn) return;
  close();
  ended("lost");
}

async function read(from, mine, heard) {
  // After an error that is not fatal, such as a damaged byte, there is another stream to read.
  while (mine === turn && from.readable) {
    const current = reader = from.readable.getReader();
    try {
      for (;;) {
        const { value, done } = await current.read();
        if (done || mine !== turn) break;
        heard(value);
      }
    } catch (error) {
      console.warn("the printer cannot be read:", error);
    } finally {
      current.releaseLock();
    }
  }
}

// Everything goes in order.
function write(bytes) {
  const [mine, target] = [turn, port];
  writing = writing.then(async () => {
    const writer = target?.writable?.getWriter();
    if (!writer) return;
    try {
      await writer.write(bytes);
    } finally {
      writer.releaseLock();
    }
  }).catch((error) => {
    // The loop that reads notices it too, if the printer is gone.
    if (mine === turn) console.warn("the printer cannot be written:", error);
  });
}

window.slicerinSerial = {
  can: () => isSecureContext && "serial" in navigator,
  open, write, close,
};
})();
