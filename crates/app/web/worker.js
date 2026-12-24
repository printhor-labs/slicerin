// Starts the program inside a worker. The first message says where its script is, and brings the
// module that the page has already compiled. The program then listens to the messages itself.
self.onmessage = async ({ data }) => {
  self.onmessage = null;
  try {
    const { default: init } = await import(data.script);
    await init({ module_or_path: data.module });
  } catch (error) {
    // Outside of this function it reaches the page as an error of the worker.
    setTimeout(() => { throw error; });
  }
};
