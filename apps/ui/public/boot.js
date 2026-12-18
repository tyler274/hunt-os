// Loads the Leptos CSR bundle. Kept as a file so the CSP needs no 'unsafe-inline'.
import init from './pkg/hunt_ui.js';

init({ module_or_path: new URL('./pkg/hunt_ui.wasm', import.meta.url) });
