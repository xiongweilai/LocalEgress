import React from "react";
import ReactDOM from "react-dom/client";
import App from "./App";
import { I18nProvider } from "./lib/i18n";
import { ThemeProvider } from "./lib/theme";
import "./index.css";
// v6.0 visual base: cosmin canvas + easing, glassmorphism four-layer glass. Loaded after `index.css` so its
// `data-theme` overrides win without touching a single 5.x style rule.
import "./styles/atlas.css";

const container = document.getElementById("root");
if (!container) {
  throw new Error("#root is missing from index.html");
}

ReactDOM.createRoot(container).render(
  <React.StrictMode>
    <ThemeProvider>
      <I18nProvider>
        <App />
      </I18nProvider>
    </ThemeProvider>
  </React.StrictMode>,
);
