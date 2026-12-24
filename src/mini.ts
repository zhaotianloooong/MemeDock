import { createApp } from "vue";
import MiniView from "./MiniView.vue";
import "./mini.css";

// 迷你窗口独立入口：不挂载管理界面，也不加载 Tailwind 运行时。
createApp(MiniView).mount("#app");
