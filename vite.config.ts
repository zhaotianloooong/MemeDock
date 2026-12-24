import { defineConfig } from "vite";
import vue from "@vitejs/plugin-vue";
import tailwindcss from "@tailwindcss/vite";

// Tauri 期望一个固定端口的开发服务器；端口被占用时直接失败，避免壳加载错地址。
export default defineConfig({
  plugins: [vue(), tailwindcss()],
  clearScreen: false,
  server: {
    port: 1420,
    strictPort: true,
    watch: { ignored: ["**/src-tauri/**"] },
  },
  build: {
    target: "chrome105",
    sourcemap: false,
    rollupOptions: {
      input: {
        main: "index.html",
        mini: "mini.html",
      },
    },
  },
});
