const { contextBridge, ipcRenderer } = require("electron");

contextBridge.exposeInMainWorld("bb", {
  invoke: (channel, ...args) => ipcRenderer.invoke(channel, ...args),
  send: (channel, payload) => ipcRenderer.send(channel, payload),
  on: (channel, cb) => {
    const fn = (_e, data) => cb(data);
    ipcRenderer.on(channel, fn);
    return () => ipcRenderer.removeListener(channel, fn);
  },
});
