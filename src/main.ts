import { createApp } from "vue";
import "./style.css";
import App from "./App.vue";
import { startTheme } from "./lib/theme";

startTheme();
createApp(App).mount("#app");
