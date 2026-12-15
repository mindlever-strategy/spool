import React from "react";
import ReactDOM from "react-dom/client";
import "./styles.css";
import CaptureView from "./views/Capture";
import SearchView from "./views/Search";
import LibraryView from "./views/Library";
import BubbleView from "./views/Bubble";

const view = new URLSearchParams(window.location.search).get("view") ?? "library";
document.documentElement.dataset.view = view;

const Root =
  view === "capture" ? CaptureView : view === "search" ? SearchView : view === "bubble" ? BubbleView : LibraryView;

ReactDOM.createRoot(document.getElementById("root") as HTMLElement).render(
  <React.StrictMode>
    <Root />
  </React.StrictMode>,
);
