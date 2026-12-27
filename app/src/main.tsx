import './monaco-workers'
import React from "react";
import ReactDOM from "react-dom/client";

// Expose Monaco in dev builds for diagnostics, e.g. monaco.editor.getModels().length
if (import.meta.env.DEV) {
  void import('monaco-editor').then(m => {
    (window as unknown as { monaco: unknown }).monaco = m
  })
}

// The standalone Communication Logs window has no workbook session, so it renders its own page
const windowLabel = (window as unknown as {
  __TAURI_INTERNALS__: { metadata: { currentWindow: { label: string } } }
}).__TAURI_INTERNALS__.metadata.currentWindow.label

const loadPage = windowLabel === 'apicize-logs'
  ? import('./logs-page')
  : import('./page')

loadPage.then(({ default: Page }) => {
  ReactDOM.createRoot(document.getElementById("root") as HTMLElement).render(
    <React.StrictMode>
      <Page />
    </React.StrictMode>,
  );
}).catch(console.error)
