# MemeDock — QQ 外置轻量化表情包库 DESIGN.md

> **文档目标**：作为 AI 编程助手（如 DeepSeek）的完整实现规范。开发时请严格按 **Milestone（里程碑）** 分阶段实现，不要一次性生成所有模块，也不要擅自替换为高内存框架（如 Electron）。

---

## 1. 项目概述与核心约束

### 1.1 目标
构建一个面向桌面端 QQ（Windows 优先，架构保留跨平台扩展性）的外置表情包管理工具：**启动快、常驻内存低、快捷键即呼即用、支持本地分类与检索、能够安全地采集与同步本地 QQ 表情包缓存，并通过迷你窗口秒发回 QQ**。

### 1.2 核心非功能指标（工程目标，非硬性保证）
| 维度 | 目标值（典型参考） | 实现约束 |
| :--- | :--- | :--- |
| **常驻后台内存（隐藏态）** | 约 15–50 MB | 避免常驻完整 Chromium 实例；按需销毁或回收 WebView 资源 |
| **迷你窗口激活态内存** | 约 40–90 MB | 缩略图懒加载 + 虚拟滚动 + 悬停才播动图 |
| **快捷键呼出延迟** | < 150 ms（常驻隐藏态） | 窗口预热隐藏；数据查询走 SQLite 索引 |
| **检索响应时间** | < 20 ms（约 10,000 条以内） | 拼音/标签/分类建索引，分页查询 |
| **安装包体积** | 约 5–15 MB | 复用系统 WebView2，不内置浏览器内核 |

### 1.3 明确的非目标（Out of Scope for MVP）
- **不做** DLL 注入、内存 Hook、抓包拦截或破解 QQ 加密数据库（避免账号风控与版本更新即崩）。
- **不做**强依赖云端后端的账号体系；坚持 **Local-First（本地优先、便携可同步）**。
- **不直接**调用不存在的 QQ 官方表情写入 API；“同步/写回 QQ”通过安全的文件扫描、剪贴板、拖放与模拟粘贴方案实现。

---

## 2. 技术选型

| 层级 | 选型 | 选型理由 |
| :--- | :--- | :--- |
| **桌面壳与后端** | **Tauri v2（Rust）** | 内存远低于 Electron，原生支持系统托盘、全局快捷键、多线程 IO 与 Win32 API |
| **前端界面** | **Vue 3 + TypeScript + Vite + Tailwind CSS** | 生态成熟、体积小、组件逻辑清晰，便于维护迷你窗口与管理窗口双视图 |
| **本地数据库** | **SQLite（`rusqlite`，启用 `bundled`）** | 零外部依赖、单文件便携、支持 WAL 并发读写与高速索引查询 |
| **图像处理** | **Rust `image` crate** | 解析首帧尺寸、格式识别、生成静态 WebP 缩略图 |
| **Windows 互操作** | **`windows-sys` / `clipboard-win`（或等价稳定 crate）** | 记录前台窗口句柄、写入 `CF_HDROP` 文件剪贴板、模拟 `Ctrl+V`、识别当前前台进程 |
| **文件监控与遍历** | **`walkdir`、`notify`、`sha2`** | 递归扫描 QQ 缓存目录、增量文件监听、SHA-256 精确去重 |
| **序列化与异步** | **`serde`、`serde_json`、`tokio`** | Tauri IPC 通信与有界并发后台任务队列 |
| **拼音转换** | **Rust `pinyin` crate（或前端 `pinyin-pro` 写入时回传）** | 在入库/重命名时预先生成全拼与首字母，查询时零运行时分词开销 |

> **依赖版本说明**：请在初始化项目时使用 `cargo` / `npm` 解析当前兼容的稳定版本，不要硬编码未经验证的冷门版本号。

---

## 3. 核心技术难点与解决方案（必读）

### 3.1 QQ 本地表情包读取与同步策略（多策略适配器）
不同版本的桌面端 QQ（如旧版 QQ / TIM 与新版 NTQQ）数据目录结构、文件命名与数据库加密状态差异较大，**不能假设单一固定路径或纯文本数据库**。为此设计 `SyncProvider` 统一接口，按可靠性分三层实现：

1. **Strategy A：`LocalFolderScanner`（MVP 核心）**
   - **路径发现**：先探测常见默认位置（如用户文档目录下的 `Tencent Files\<QQ号>\` 及常见子目录如 `Image`、`CustomFace`、`nt_qq\nt_data\Emoji` 等，实际路径因版本和用户自定义存储位置而异），并**允许用户手动选择/添加任意目录**。
   - **魔数识别（Magic Bytes），禁止只看后缀名**：QQ 缓存文件常为无扩展名或自定义缓存后缀。读取文件前 16 字节判断真实格式：
     - GIF：`GIF87a` / `GIF89a`
     - PNG：`89 50 4E 47 0D 0A 1A 0A`
     - JPEG：`FF D8 FF`
     - WebP：`RIFF....WEBP`
     - BMP：`42 4D`（可选，入库时可转为 PNG）
   - **噪声过滤**：默认过滤极小图标（如文件 < 1 KB 或宽/高 < 32 px，可在设置中调整）。
   - **去重与增量同步**：计算文件 `SHA-256` 跳过已入库内容；记录文件修改时间与路径映射，避免重复扫描全量解码。遇到正在被 QQ 写入锁定的文件时跳过并加入重试队列，避免报错中断。
   - **安全边界**：如遇到 SQLite 加密文件，仅跳过，不尝试破解密钥。

2. **Strategy B：`ClipboardWatcher`（P1 便捷采集）**
   - 轮询或监听 Windows `GetClipboardSequenceNumber()`（开销极低）。
   - **进程白名单过滤**：仅在采集瞬间前台进程为 `QQ.exe` / `TIM.exe`（可配置添加其他软件）时触发采集提示，避免把用户日常写代码、截屏的图片塞满表情库。
   - 支持两种模式：弹出轻量气泡确认入库 / 静默收入「未分类 Inbox」。

3. **Strategy C：拖入采集与写回 QQ（双向衔接）**
   - **入库**：支持将 QQ 聊天窗口中的图片或本地文件夹直接拖拽到迷你窗口/桌面拖放悬浮球。
   - **写回/发送到 QQ**：不依赖私有注入接口。通过 `CF_HDROP` 剪贴板粘贴或原生文件拖出（Drag-out）将原图直接送入 QQ 聊天框，用户发送后如需同步进 QQ 云端“收藏的表情”，直接在 QQ 内右键添加一次即可。
   - 预留 `ExternalExportAdapter` 空接口，便于未来若有官方开放接口或用户自建插件时解耦接入。

### 3.2 Windows 剪贴板与动图保真机制
**常见踩坑**：如果只把解码后的位图（`CF_DIB` / `CF_BITMAP`）写入剪贴板，`.gif` 或动态 `.webp` 粘贴到 QQ 中通常会变成**静态第一帧**。

- **默认模式 `file_drop`（推荐）**：向剪贴板写入 Windows `CF_HDROP` 格式，指向库内真实的 `.gif` / `.webp` / `.png` 绝对路径。QQ 可直接读取文件并保留动画。
- **兼容模式 `bitmap`**：当目标应用不是 QQ 且不接受 `CF_HDROP` 时，按需转为位图/PNG 写入。
- **智能模式 `smart`（设置项）**：根据前台窗口进程名决定格式（QQ/微信等聊天工具优先 `file_drop`）。

### 3.3 焦点保存、自动粘贴与 UIPI 权限降级
快捷键呼出后的完整生命周期：
1. 用户按下全局快捷键（默认 `Alt+E`，可配置且需处理键位冲突）。
2. **立即**调用 `GetForegroundWindow()` 保存调用前的目标窗口句柄 `prev_hwnd`。
3. 计算迷你窗口弹出坐标（鼠标所在显示器或上次记忆位置，严格限制在当前显示器工作区内并处理 DPI 缩放），显示并聚焦迷你窗口。
4. 用户点击表情或用方向键 + `Enter` 选中。
5. 写入剪贴板 → 隐藏迷你窗口 → 若开启 `auto_paste`：调用 `SetForegroundWindow(prev_hwnd)` 恢复焦点 → 等待可配置延迟（默认约 100 ms，range 50–300 ms）→ 通过 `SendInput` 发送 `Ctrl+V`。
6. 可选开关 `auto_send`（**默认关闭**）：粘贴后再发 `Enter`，防止社死误发。
7. **权限降级提示**：若目标 QQ 以管理员权限运行而 MemeDock 为普通权限，Windows UIPI 会拦截 `SendInput`。捕获失败或检测到权限不匹配时，不要崩溃，改为轻量 Toast 提示“已复制到剪贴板，请手动 Ctrl+V”。

### 3.4 低内存渲染核心策略
1. **双文件机制**：入库时保存原图（`library/<hash前2位>/<sha256>.<ext>`），同时异步生成静态 WebP 首帧缩略图（`thumbs/<hash前2位>/<sha256>.webp`，最长边建议 160 px）。
2. **悬停播放（Hover-to-Animate）**：列表默认全部渲染轻量静态缩略图；仅当鼠标悬停或键盘焦点停留超过约 150 ms 时切换为原图播放，离开立即切回缩略图释放解码帧内存。
3. **虚拟滚动（Virtual Grid）**：仅挂载可视区域及上下少量缓冲行 DOM，避免几千个表情同时存在 DOM 中。
4. **隐藏态内存策略（可配置）**：
   - `fast`（默认）：主/迷你窗口 `hide()` 到托盘，呼出极快。
   - `eco`：隐藏超过设定时间（如 5 分钟）后释放前端 WebView 或销毁非必要窗口实例，下次快捷键呼出时重建（内存更低，代价是冷唤醒约 200–500 ms）。
5. **单实例锁**：重复启动 exe 时唤醒已有实例并退出新进程。
6. **相对路径便携设计**：数据库内仅存相对 `data_root` 的路径，整个目录复制到新电脑或通过 OneDrive / WebDAV / Syncthing 同步即可无缝复用。

---

## 4. 功能规划与拓展清单

### P0（MVP 必备）
- [ ] 系统托盘常驻、开机自启开关、单实例运行
- [ ] 全局快捷键呼出/收起迷你窗口（支持自定义与冲突检测）
- [ ] 迷你窗口：置顶、失焦自动隐藏、图钉锁定不隐藏、记住位置或跟随鼠标
- [ ] 本地表情导入（文件选择、文件夹批量导入、拖拽入库）
- [ ] QQ 本地目录探测 + 魔数扫描 + `SHA-256` 去重 + 增量同步
- [ ] 表情命名、自定义分类、多标签管理、未分类 Inbox
- [ ] 极速检索：名称、别名、全拼、拼音首字母（如 `滑稽` / `huaji` / `hj`）、分类/标签筛选
- [ ] 一键发送流程：`CF_HDROP` 剪贴板复制、可选自动粘贴回原 QQ 窗口、使用次数统计
- [ ] 缩略图缓存 + 悬停播动图 + 虚拟滚动
- [ ] 完整管理窗口：批量移动分类、批量打标、重命名、删除（移入回收站或物理删除）、定位源文件

### P1（体验增强与高级同步）
- [ ] 剪贴板自动捕获（按前台进程过滤 `QQ.exe` / `TIM.exe`）
- [ ] **感知哈希（dHash）相似去重**：识别“模糊缩略图 vs 高清原图”，提供并排对比与一键保留高清版、合并标签/使用记录
- [ ] 智能视图：常用（按频次+衰减权重）、最近使用、收藏置顶、未分类、大文件排查（> 2 MB / 超长 GIF）
- [ ] 悬停大图预览窗（鼠标停顿自动放大查看表情文字）
- [ ] 迷你窗口**屏幕贴边隐藏**模式（可选，像 QQ 侧边栏一样移到边缘呼出）
- [ ] 导入/导出完整备份包（`.zip` 或 JSON 元数据 + 资源目录），方便跨机迁移
- [ ] 主题适配：浅色 / 深色 / 跟随系统，可选 Windows 11 Mica/Acrylic 毛玻璃效果

### P2（差异化拓展功能）
- [ ] **离线 OCR 搜图**：调用 Windows 原生 `Windows.Media.Ocr`（零额外模型体积）提取表情包内文字存入 `ocr_text`，支持搜“你不对劲”“收到”直接找到无命名的表情
- [ ] **隐私/社死防护（Boss Mode）**：给特定分类标记 `is_hidden` / `is_nsfw`，平时在迷你窗口默认隐藏，通过快捷开关或口令临时解锁，避免投屏/办公室翻车
- [ ] **简易改字/配文工坊**：基于前端 Canvas 为常见模板表情快速叠加文字并另存为新表情（支持导出 PNG/静态图，动图帧处理可放后续）
- [ ] **原生拖出（Drag-out）**：从迷你窗口直接拖拽表情到 QQ 聊天窗或任意软件
- [ ] **使用习惯统计**：显示库容量、格式分布、僵尸表情（超过 90 天未使用）清理建议
- [ ] **快捷键直达分类 / 置顶数字槽**：迷你窗口中 `Alt+1~9` 直接发送前 9 个高频/置顶表情

---

## 5. 目录结构

```text
memedock/
├── DESIGN.md
├── package.json
├── vite.config.ts
├── tsconfig.json
├── src/                          # 前端（Vue 3 + TS）
│   ├── main.ts
│   ├── mini.ts                   # 迷你窗口独立入口（保持超轻量）
│   ├── manager.ts                # 管理窗口入口（按需打开，不常驻）
│   ├── types/
│   │   └── models.ts             # 与 Rust 对应的 TS 类型
│   ├── api/
│   │   └── ipc.ts                # Tauri invoke 封装
│   ├── stores/
│   │   ├── miniStore.ts
│   │   └── libraryStore.ts
│   ├── components/
│   │   ├── VirtualStickerGrid.vue
│   │   ├── StickerCard.vue       # 静态缩略图 + Hover 播动图
│   │   ├── SearchBar.vue
│   │   ├── CategoryBar.vue
│   │   ├── HoverPreview.vue
│   │   └── InspectorPanel.vue
│   └── views/
│       ├── MiniView.vue
│       ├── ManagerView.vue
│       ├── SyncView.vue
│       └── SettingsView.vue
└── src-tauri/                    # Rust 后端
    ├── Cargo.toml
    ├── tauri.conf.json
    ├── capabilities/
    │   └── default.json          # Tauri v2 权限声明（勿遗漏）
    └── src/
        ├── main.rs
        ├── lib.rs
        ├── error.rs              # 统一错误类型（序列化给前端）
        ├── state.rs              # AppState（DB 连接池/互斥锁、prev_hwnd、任务队列）
        ├── db/
        │   ├── mod.rs
        │   ├── migrations.rs     # Schema 初始化与版本升级
        │   └── queries.rs        # CRUD、搜索、统计、去重查询
        ├── core/
        │   ├── format_detect.rs  # Magic Bytes 格式嗅探
        │   ├── hash.rs           # SHA-256 与 dHash
        │   ├── thumbnail.rs      # 首帧提取与 WebP 缩略图生成
        │   ├── pinyin_util.rs    # 全拼/首字母生成
        │   └── importer.rs       # 统一入库管线（验证 -> 去重 -> 落盘 -> 缩略图 -> 写库）
        ├── sync/
        │   ├── mod.rs            # SyncProvider trait
        │   ├── qq_probe.rs       # QQ 数据目录探测
        │   ├── folder_scanner.rs # 本地文件夹扫描 + 增量监听
        │   └── clipboard_watch.rs# P1 剪贴板监听（进程过滤）
        ├── platform/
        │   ├── mod.rs
        │   └── windows.rs        # CF_HDROP、GetForegroundWindow、SendInput、进程名检测
        └── commands/
            ├── mod.rs
            ├── sticker_cmd.rs
            ├── category_cmd.rs
            ├── sync_cmd.rs
            ├── window_cmd.rs
            └── settings_cmd.rs
```

### 运行时便携数据目录（`data_root`）
默认位于应用数据目录或用户自定义便携目录（如 `D:\MemeDockData\`）：
```text
data_root/
├── library.db                    # SQLite 主库（WAL 模式）
├── library/                      # 原始表情文件（按 SHA-256 前 2 位分桶）
│   └── a3/
│       └── a3f9...c21.gif
├── thumbs/                       # 静态 WebP 缩略图（可随时删除重建）
│   └── a3/
│       └── a3f9...c21.webp
└── trash/                        # 软删除暂存目录
```

---

## 6. SQLite 数据库设计（DDL）

初始化时需执行：`PRAGMA journal_mode = WAL; PRAGMA foreign_keys = ON; PRAGMA synchronous = NORMAL;`。

```sql
CREATE TABLE IF NOT EXISTS categories (
    id          INTEGER PRIMARY KEY AUTOINCREMENT,
    name        TEXT NOT NULL UNIQUE,
    icon        TEXT DEFAULT '',
    sort_order  INTEGER NOT NULL DEFAULT 0,
    is_hidden   INTEGER NOT NULL DEFAULT 0,   -- 1: 隐私隐藏分类（P2）
    is_system   INTEGER NOT NULL DEFAULT 0,   -- 1: 系统内置（如“未分类”）
    created_at  INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS stickers (
    id            INTEGER PRIMARY KEY AUTOINCREMENT,
    sha256        TEXT NOT NULL UNIQUE,
    dhash         TEXT DEFAULT '',            -- 16位十六进制感知哈希，用于近似去重
    file_path     TEXT NOT NULL,              -- 相对 data_root 的路径
    thumb_path    TEXT NOT NULL DEFAULT '',
    orig_filename TEXT DEFAULT '',
    format        TEXT NOT NULL,              -- gif | png | jpg | webp | bmp
    is_animated   INTEGER NOT NULL DEFAULT 0,
    width         INTEGER NOT NULL DEFAULT 0,
    height        INTEGER NOT NULL DEFAULT 0,
    file_size     INTEGER NOT NULL DEFAULT 0,
    name          TEXT NOT NULL DEFAULT '',
    aliases       TEXT NOT NULL DEFAULT '',   -- 逗号分隔的别名/关键词
    pinyin_full   TEXT NOT NULL DEFAULT '',   -- 预生成全拼（小写无空格）
    pinyin_abbr   TEXT NOT NULL DEFAULT '',   -- 预生成首字母（小写）
    ocr_text      TEXT NOT NULL DEFAULT '',   -- P2 离线 OCR 提取文字
    category_id   INTEGER REFERENCES categories(id) ON DELETE SET NULL,
    source_type   TEXT NOT NULL DEFAULT 'manual', -- manual | qq_scan | clipboard | drag
    source_ref    TEXT DEFAULT '',            -- 原始来源路径或来源说明
    use_count     INTEGER NOT NULL DEFAULT 0,
    is_pinned     INTEGER NOT NULL DEFAULT 0,
    is_favorite   INTEGER NOT NULL DEFAULT 0,
    is_trashed    INTEGER NOT NULL DEFAULT 0, -- 软删除标记
    last_used_at  INTEGER,
    created_at    INTEGER NOT NULL,
    updated_at    INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS tags (
    id    INTEGER PRIMARY KEY AUTOINCREMENT,
    name  TEXT NOT NULL UNIQUE,
    color TEXT DEFAULT ''
);

CREATE TABLE IF NOT EXISTS sticker_tags (
    sticker_id INTEGER NOT NULL REFERENCES stickers(id) ON DELETE CASCADE,
    tag_id     INTEGER NOT NULL REFERENCES tags(id) ON DELETE CASCADE,
    PRIMARY KEY (sticker_id, tag_id)
);

CREATE TABLE IF NOT EXISTS sync_sources (
    id           INTEGER PRIMARY KEY AUTOINCREMENT,
    name         TEXT NOT NULL,
    source_type  TEXT NOT NULL,               -- qq_folder | custom_folder
    path         TEXT NOT NULL UNIQUE,
    enabled      INTEGER NOT NULL DEFAULT 1,
    auto_watch   INTEGER NOT NULL DEFAULT 0,
    min_size_kb  INTEGER NOT NULL DEFAULT 1,
    min_dim_px   INTEGER NOT NULL DEFAULT 32,
    last_scan_at INTEGER
);

CREATE TABLE IF NOT EXISTS sync_logs (
    id                INTEGER PRIMARY KEY AUTOINCREMENT,
    source_id         INTEGER REFERENCES sync_sources(id) ON DELETE SET NULL,
    status            TEXT NOT NULL,          -- ok | partial | error
    scanned_count     INTEGER NOT NULL DEFAULT 0,
    imported_count    INTEGER NOT NULL DEFAULT 0,
    skipped_dup_count INTEGER NOT NULL DEFAULT 0,
    error_count       INTEGER NOT NULL DEFAULT 0,
    message           TEXT DEFAULT '',
    created_at        INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS settings (
    key   TEXT PRIMARY KEY,
    value TEXT NOT NULL                       -- JSON 字符串
);

-- 检索与排序高频索引
CREATE INDEX IF NOT EXISTS idx_stickers_cat ON stickers(is_trashed, category_id);
CREATE INDEX IF NOT EXISTS idx_stickers_use ON stickers(is_trashed, is_pinned DESC, use_count DESC, last_used_at DESC);
CREATE INDEX IF NOT EXISTS idx_stickers_recent ON stickers(is_trashed, last_used_at DESC);
CREATE INDEX IF NOT EXISTS idx_stickers_pinyin_abbr ON stickers(pinyin_abbr);
CREATE INDEX IF NOT EXISTS idx_stickers_dhash ON stickers(dhash);
CREATE INDEX IF NOT EXISTS idx_sticker_tags_tag ON sticker_tags(tag_id);

-- 默认分类
INSERT OR IGNORE INTO categories (id, name, icon, sort_order, is_system, created_at)
VALUES (1, '未分类', 'inbox', 0, 1, strftime('%s','now'));
```

### 默认设置项（`settings` 表建议键）
| Key | 默认值 | 说明 |
| :--- | :--- | :--- |
| `global_hotkey` | `"Alt+E"` | 呼出/隐藏迷你窗口快捷键 |
| `data_root` | `""`（空则用默认 AppData） | 便携数据目录路径 |
| `popup_position_mode` | `"cursor"` | `cursor`（跟随鼠标）/ `remember`（记住位置） |
| `clipboard_mode` | `"smart"` | `file_drop` / `bitmap` / `smart` |
| `auto_paste` | `true` | 选中后是否自动切回并发送 `Ctrl+V` |
| `auto_paste_delay_ms` | `100` | 恢复焦点后粘贴前等待毫秒数 |
| `auto_send` | `false` | 粘贴后是否自动按 `Enter`（默认关） |
| `hover_play_delay_ms` | `150` | 悬停多久后开始播放动图 |
| `hide_memory_mode` | `"fast"` | `fast`（仅隐藏）/ `eco`（空闲释放 WebView） |
| `clipboard_watch_enabled` | `false` | 是否开启 P1 剪贴板监听 |
| `clipboard_watch_processes` | `["QQ.exe","TIM.exe"]` | 允许自动捕获的前台进程 |
| `show_hidden_categories` | `false` | 是否临时显示隐私隐藏分类 |

---

## 7. Tauri IPC 接口契约

所有命令统一返回 `Result<T, AppError>`，`AppError` 序列化结构为 `{ code: string, message: string }`。

### 7.1 表情查询与操作
| Command | 参数 | 返回值 | 说明 |
| :--- | :--- | :--- | :--- |
| `search_stickers` | `{ query?: string, smartView?: 'all'\|'frequent'\|'recent'\|'favorite'\|'inbox'\|'trashed', categoryId?: number, tagIds?: number[], animatedOnly?: boolean, includeHidden?: boolean, limit: number, offset: number }` | `{ items: StickerDto[], total: number }` | 综合检索与分页 |
| `get_sticker_detail` | `{ id: number }` | `StickerDetailDto` | 含标签列表、绝对路径、来源 |
| `update_sticker` | `{ id: number, name?: string, aliases?: string, categoryId?: number\|null, tagNames?: string[], isPinned?: boolean, isFavorite?: boolean }` | `StickerDetailDto` | 更新时自动重算拼音 |
| `batch_update_stickers` | `{ ids: number[], categoryId?: number\|null, addTags?: string[], removeTags?: string[], trash?: boolean }` | `{ updated: number }` | 批量操作 |
| `delete_stickers` | `{ ids: number[], permanent: boolean }` | `{ deleted: number }` | 软删除或永久删除文件与记录 |
| `restore_stickers` | `{ ids: number[] }` | `{ restored: number }` | 从回收站恢复 |
| `import_files` | `{ paths: string[], categoryId?: number, sourceType?: string }` | `ImportReport` | 统一入库管线 |
| `use_sticker` | `{ id: number, autoPaste?: boolean }` | `{ clipboardMode: string, autoPasted: boolean, warning?: string }` | 写入剪贴板、计数+1、隐藏窗口并按需粘贴 |
| `reveal_in_explorer` | `{ id: number }` | `()` | 在资源管理器中选中文件 |
| `find_duplicates` | `{ maxHammingDistance: number }` | `DuplicateGroupDto[]` | P1 基于 `dhash` 查重 |
| `merge_duplicate_group` | `{ keepId: number, removeIds: number[] }` | `()` | 保留高清图，合并标签与使用次数 |

### 7.2 分类、标签、同步与系统
| Command | 参数 | 返回值 | 说明 |
| :--- | :--- | :--- | :--- |
| `list_categories` | `{ includeHidden?: boolean }` | `CategoryDto[]` | 含每类表情计数 |
| `upsert_category` | `{ id?: number, name: string, icon?: string, sortOrder?: number, isHidden?: boolean }` | `CategoryDto` | 新增或编辑分类 |
| `delete_category` | `{ id: number }` | `()` | 删除后原表情归入“未分类” |
| `list_tags` | `()` | `TagDto[]` | 标签及计数 |
| `probe_qq_dirs` | `()` | `CandidateDirDto[]` | 自动探测候选 QQ 目录及估算文件数 |
| `list_sync_sources` | `()` | `SyncSourceDto[]` | 获取已配置的扫描源 |
| `upsert_sync_source` | `SyncSourceInput` | `SyncSourceDto` | 新增/修改扫描目录与阈值 |
| `trigger_sync` | `{ sourceId?: number }` | `SyncJobStarted` | 异步启动扫描，通过 Tauri Event `sync://progress` 推送进度 |
| `list_sync_logs` | `{ limit: number }` | `SyncLogDto[]` | 查看同步历史 |
| `get_settings` / `update_settings` | `Partial<Settings>` | `Settings` | 热生效（含重新注册快捷键） |
| `open_manager_window` | `{ initialTab?: string }` | `()` | 按需创建/唤醒管理窗口 |
| `toggle_mini_pin` | `{ pinned: boolean }` | `()` | 切换失焦自动隐藏 |
| `rebuild_thumbnails` | `()` | `()` | 重建缺失缩略图 |

### 7.3 后端推送事件（Events）
- `sync://progress`：`{ sourceId, scanned, imported, skippedDup, errors, currentFile, done }`
- `library://changed`：`{ reason: 'import' | 'update' | 'delete' | 'sync' }`（迷你窗口监听后轻量刷新）
- `clipboard://captured`（P1）：`{ tempPath, format, previewThumb }`（前端弹出小气泡确认入库或忽略）
- `hotkey://conflict`：`{ hotkey, message }`

---

## 8. 界面与交互设计（UI/UX）

### 8.1 迷你窗口（Mini Popup — 默认高频入口）
- **形态**：无边框圆角窗口，默认宽约 `380 px`、高约 `480 px`（可拖拽边缘调整并记住尺寸），`alwaysOnTop = true`，`skipTaskbar = true`。
- **结构（从上到下四层，极简无废话）**：
  1. **顶部搜索区**：自动聚焦输入框，支持直接打中文/拼音/首字母；右侧附带小图标按钮：「图钉锁定」「展开管理窗口」。
  2. **分类标签条**：单行横向滚轮切换（`常用` | `最近` | `全部` | `未分类` | `收藏` | 自定义分类）。
  3. **虚拟滚动表情网格**：默认 4 列正方形卡片（可选 3/4/5 列），显示静态 WebP 缩略图；右上角小角标标示 `GIF` / `置顶`；鼠标悬停约 150 ms 播放动图并在底部浮出名称（支持开启悬停大图预览）。支持将外部图片**直接拖进网格区**触发入库。
  4. **底部状态栏（约 26 px）**：左侧显示当前结果数与同步进行状态点，右侧显示快捷键提示（`Enter` 发送、`Esc` 收起、`Ctrl+K` 改名/移分类）。
- **键盘流闭环**：`Alt+E` → 直接输入 `hj` → `↓` / `→` 选图 → `Enter` 自动贴入 QQ 并收起。全程可脱离鼠标完成。
- **失焦逻辑**：未锁定图钉时 `blur` 事件自动隐藏（注意防止点击系统文件选择器或右键菜单时误关闭，通过状态标志 `suppressAutoHide` 控制）。

### 8.2 完整管理窗口（Manager Window — 按需创建）
关闭即真正销毁 WebView 实例，把内存还给系统。采用经典三栏布局：
- **左侧导航栏**：智能视图 + 分类列表（支持拖拽排序与拖拽表情入分类）+ 标签云 + 「QQ 同步中心」「设置」入口。
- **中间内容区**：工具栏（导入文件/文件夹、查重工具、筛选动图/格式、排序）+ 支持框选与 `Ctrl`/`Shift` 多选的表情网格 + 底部悬浮批量操作条。
- **右侧属性面板（Inspector）**：大图预览、修改名称/别名（实时预览拼音结果）、修改分类、增删标签、置顶/收藏/隐藏开关、显示尺寸/格式/体积/来源路径、快捷操作（复制原图、定位文件、移入回收站）。

---

## 9. 边界条件、错误处理与安全

1. **资源协议安全**：通过 Tauri `asset` 协议（`convertFileSrc`）加载 `data_root/thumbs` 与 `data_root/library` 文件，在 `tauri.conf.json` 中严格收窄 `assetProtocol.scope`，避免任意本地路径暴露。
2. **文件被占用/权限拒绝**：扫描 QQ 缓存目录时遇到 `PermissionDenied` 或正在写入的锁文件，记录 `error_count` 并继续，严禁 panic 导致整次同步中止。
3. **损坏或伪装图片**：魔数校验通过但 `image` 解码失败的文件，记录错误日志，不写入脏记录。
4. **超长/超大动图**：单文件超过阈值（如 20 MB）时入库给予提示但允许导入；生成缩略图时限制最大解码尺寸与超时，防止恶意构造图像撑爆内存。
5. **快捷键冲突**：注册失败时不得静默失败，写入日志并弹窗/托盘通知用户重新绑定。
6. **高 DPI 与多显示器**：迷你窗口定位使用物理/逻辑坐标统一换算，确保副屏或 125%/150% 缩放下不跑出屏幕边界。
7. **数据库并发**：所有写操作通过单一异步写入通道或 `Mutex<Connection>` 串行化，避免 `SQLITE_BUSY`；缩略图生成放在独立工作线程，**不得**持有 DB 锁等待图像解码。
8. **回收站与删除保护**：默认软删除（`is_trashed = 1`）；“清空回收站”需二次确认后再物理删除文件与缩略图。

---

## 10. 实施里程碑（供 DeepSeek 分步实现）

> 请严格按以下顺序逐阶段编码、构建与自测，每个里程碑验收通过后再进入下一个。

### Milestone 1：骨架、数据库与本地导入管线
- 初始化 Tauri v2 + Vue 3 + TypeScript + Tailwind 工程，配置单实例、托盘占位、asset 协议权限。
- 完成 `db/migrations.rs`、`core/format_detect.rs`、`core/hash.rs`、`core/thumbnail.rs`、`core/importer.rs`。
- **验收标准**：能拖入或选择多张 PNG/JPG/GIF/WebP 图片（含无后缀但魔数正确的图），自动去重落盘、生成静态 WebP 缩略图并入库 SQLite，前端能分页读取展示。

### Milestone 2：迷你窗口、快捷键与动图粘贴闭环
- 完成全局快捷键注册、无边框置顶迷你窗口、失焦自动隐藏与图钉锁定、DPI 安全定位。
- 实现 `platform/windows.rs`（`GetForegroundWindow`、`CF_HDROP`、焦点恢复、`SendInput Ctrl+V`、UIPI 降级提示）。
- 完成 `VirtualStickerGrid.vue`（虚拟滚动 + 悬停播放动图）与全键盘导航（方向键 + Enter + Esc）。
- **验收标准**：在 QQ 聊天框按 `Alt+E` 弹出窗口，选一张动态 GIF 按 `Enter`，窗口收起且 QQ 输入框收到**可播放的动态表情**；闲置时内存符合轻量化预期。

### Milestone 3：命名、分类、标签、拼音检索与管理窗口
- 实现 `pinyin_util.rs`、`category_cmd.rs`、完整 `search_stickers`、软删除/恢复、批量操作。
- 实现按需创建/销毁的 `ManagerView.vue`（三栏布局 + 属性编辑面板）。
- **验收标准**：给表情命名“滑稽微笑”后，输入 `hj`、`huaji` 或 `微笑` 均能在 20 ms 内搜出；关闭管理窗口后进程内存显著回落。

### Milestone 4：QQ 本地目录探测与同步中心
- 实现 `sync/qq_probe.rs`、`sync/folder_scanner.rs`、`sync/mod.rs`（`SyncProvider`）。
- 接入后台有界并发队列、`sync://progress` 事件流、增量同步与 `sync_logs` 记录。
- 完成后补全 `SyncView.vue`（候选目录勾选、手动添加、阈值设置、进度条与日志）。
- **验收标准**：指定测试目录（含混合扩展名、无后缀图片、小图标噪声、重复文件），同步后准确跳过噪声和重复文件，不卡顿 UI，重新扫描不产生重复数据。

### Milestone 5：P1/P2 拓展与性能打磨
- 实现剪贴板进程过滤监听（`QQ.exe` / `TIM.exe`）。
- 实现 `dHash` 感知去重与合并 UI。
- 实现 `hide_memory_mode = "eco"`、备份导出/导入、贴边隐藏、Windows 原生 OCR 搜图与隐私隐藏分类。
- **验收标准**：10,000 张模拟数据下滚动流畅、检索不卡顿、后台低内存稳定运行。