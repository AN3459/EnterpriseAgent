const { contextBridge, ipcRenderer } = require('electron');

contextBridge.exposeInMainWorld('eaDesktop', {
  isSmokeTest: process.argv.includes('--ea-smoke-test') || process.argv.includes('--smoke-test'),
  pickDirectory: () => ipcRenderer.invoke('ea:pick-directory'),
  getDefaultWorkspace: () => ipcRenderer.invoke('ea:default-workspace'),
  getDaemonStatus: () => ipcRenderer.invoke('ea:daemon-status'),
  notifySmokeReady: (payload) => ipcRenderer.send('ea:smoke-ready', payload),
});
