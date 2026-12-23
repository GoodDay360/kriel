/* @refresh reload */
import { render } from "solid-js/web";
import "./index.css";
import App from "./App";
import { initThemeRuntime } from "./lib/themeRuntime";
import { installGlobalRipple } from "./lib/ripple";

initThemeRuntime();
installGlobalRipple();

const root = document.getElementById("root");
if (!root) throw new Error("Missing #root element");

render(() => <App />, root);
