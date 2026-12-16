import React from "react";
import ReactDOM from "react-dom/client";

import App from "./App";
import "./styles.css";

if (import.meta.env.DEV || import.meta.env.TAURI_ENV_DEBUG === "true") {
  void import("./diag").then(({ startDiagnostics }) => startDiagnostics());
}

ReactDOM.createRoot(document.getElementById("root")!).render(
  <React.StrictMode>
    <App />
  </React.StrictMode>,
);
