const { invoke } = window.__TAURI__.core;
const { listen } = window.__TAURI__.event;

const status = document.getElementById("status");
invoke("get_status").then((text) => (status.textContent = text));
listen("status", (event) => (status.textContent = event.payload));
