import { getCurrentWindow } from "@tauri-apps/api/window";
import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import "./styles.css";

const label = getCurrentWindow().label;
const page = label === "start-panel"
  ? import("./StartPanel").then(({ StartPanel }) => StartPanel)
  : import("./App").then(({ App }) => App);

void page.then((Page) => {
  createRoot(document.getElementById("root")!).render(<StrictMode><Page /></StrictMode>);
});
