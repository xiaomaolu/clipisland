# 布吉岛 — Windows 原生灵动岛剪贴板管理工具

原生 Rust + Win32 + Direct2D/DirectWrite + SQLite WAL/FTS5 实现，**零 Electron / 零 WebView2 主界面依赖**，本地优先、低内存常驻。

> 正式名称为 **布吉岛**；代码仓库、crate、可执行文件名与数据目录仍沿用 `ClipIsland` 标识以保持兼容。

## 自定义顶部触发

在托盘菜单或展开面板中打开 **设置 → 顶部触发**。更改立即生效，旧配置保留原来的触发范围和停留时间。

![布吉岛 顶部触发设置](docs/trigger-settings.png)

| 打开方式 | 收起时 | 如何展开 |
| --- | --- | --- |
| 隐藏悬停 | 隐藏图标和复制提示 | 指针停留在屏幕顶边的指定区域 |
| 显示悬停 | 保留图标 | 悬停图标、进入热区或点击图标 |
| 显示点击 | 保留图标 | 点击图标，悬停和快速上甩均不触发 |
| 仅快捷键 | 隐藏图标和复制提示 | 使用快捷键或托盘菜单 |

- 鼠标经常移到浏览器标签栏时，可以选择 **显示悬停 → 仅图标**。这样经过屏幕顶边不会展开面板。
- 希望桌面完全干净时，可以选择 **隐藏悬停 → 居中 → 160 px 宽 → 6 px 高**。关闭快速上甩后，指针必须停满设定时间。
- 顶部位置按当前显示器的宽度定位，热区宽高使用屏幕像素。选择全宽时，位置只影响图标和面板。靠右展开时，竖版预览可自动停靠到左侧。
- 快捷键和托盘入口在所有模式下均保留。**外观与启动** 页可调整排版、主题、低功耗和开机启动。

## 桌面页签

在托盘菜单或展开面板中打开 **设置 → 桌面页签**，或在托盘菜单点击 **桌面页签设置...**。
桌面页签是独立于顶部灵动岛的桌面卡片，首期提供 **自定义文本** 模块（天气、网速等模块后续在同一套卡片框架中扩展）。

- **新增 / 编辑 / 删除**：在设置页点击「＋ 添加」或已有页签行；右键页签也可编辑、删除或打开设置。
- **文字与外观**：标题（可选，带强调色小条）、多行正文、宽度/高度、圆角、背景色/标题色/正文色/强调色（十六进制或系统取色器）、整体不透明度、标题/正文字号。
- **显示层级**：每张页签可单独选择「置顶显示」（浮于所有窗口之上）或「桌面层」（被普通窗口遮挡，回到桌面时可见）。
- **鼠标穿透**：可单独开启/关闭；开启后完全穿透鼠标输入，关闭时可拖动卡片、拖任意边或边角缩放尺寸，并支持右键菜单。
- **位置与数据**：位置保存在 `config.json` 的 `desktop_widgets` 字段中（`config.json` 需为无 BOM 的 UTF-8）；配置位于 `AppConfig` 内，不改变既有剪贴板数据。

## 架构概览

```text
clipisland/
├── crates/
│   ├── clipisland-core/   # 跨平台可测核心引擎
│   │   ├── model.rs       # 数据模型、查询与性能指标
│   │   ├── config.rs      # PRD 默认配置、边界校验与便携模式路径
│   │   ├── widgets.rs     # 桌面页签配置模型、默认值与校验（首期自定义文本）
│   │   ├── normalizer.rs  # CF_HDROP > Image > Rich > Text/URL 归一化与缩略图
│   │   ├── search.rs      # 中文 bigram + ASCII 前缀 FTS5 分词器（支持 2 字中文检索）
│   │   ├── storage.rs     # SQLite WAL + FTS5 + 外置 Blobs/Thumbs + 分类限额淘汰 + 3 份数据库快照与恢复校验
│   │   ├── privacy.rs     # 敏感进程/标题排除、凭证识别、脱敏、AES-256-GCM + DPAPI 接口
│   │   ├── trigger.rs     # 顶部热区停留/上甩状态机 + 全屏/RDP 静音 + 自动收起
│   │   ├── preview.rs     # 5MB 文本预览截断、Markdown 链接、实时文件存在校验
│   │   └── diagnostics.rs # 脱敏日志与性能采样
│   └── clipisland-app/    # Windows 10/11 原生应用
│       ├── clipisland.manifest        # Per-Monitor V2 DPI Aware 清单
│       └── src/
│           ├── ui_model.rs            # 灵动岛状态与键盘提前滚动视图模型
│           └── platform_win/
│               ├── clipboard.rs       # AddClipboardFormatListener + 自写防环 + 3 次退避重试
│               ├── dpapi.rs           # Windows DPAPI 密钥保护
│               ├── edge_trigger.rs    # 轻量 WH_MOUSE_LL 边缘热区 + 全屏/远桌面检测
│               ├── dwm.rs             # Win11 Acrylic/圆角 + Win10 降级 + 进程内存采样
│               ├── hotkey.rs          # Ctrl+Shift+V / Ctrl+Shift+Alt+V 全局热键
│               ├── tray.rs            # 系统托盘与右键菜单
│               ├── autostart.rs       # 可选开机自启（默认关）
│               ├── desktop_widgets.rs # 桌面页签：独立分层窗口、Direct2D 卡片渲染、拖动/缩放/穿透/右键
│               ├── desktop_widget_editor.rs # 桌面页签编辑对话框（原生控件 + 取色器）
│               └── island_window.rs   # 非激活置顶 HWND + Direct2D 灵动岛与自适应预览渲染
└── .github/workflows/windows-ci.yml   # Windows x64 构建、测试与无 Electron/WebView2 扫描
```

## 快速构建与测试

### 1. 运行核心测试（Windows / Linux / macOS 通用）
```bash
cargo test --workspace
```

### 2. 在 Windows 10/11 x64 构建发布版
```powershell
cargo build --release -p clipisland-app
# 生成单一原生二进制：target\release\clipisland.exe
# 便携模式启动（数据存储在程序同级 ClipIslandData）：
.\target\release\clipisland.exe --portable
```

## 默认快捷键与操作
- `Alt + V`（可在 **设置 → 快捷键与粘贴** 自定义并热切换）：呼出 / 收起灵动岛
- `Ctrl + Shift + Alt + V`（可自定义）：暂停 / 恢复剪贴板记录
- **一键直接粘贴**：默认开启，选中条目回车/点击后自动切回原窗口并执行粘贴（可在设置中关闭为仅复制）
- 鼠标移至屏幕顶部 `6px` 热区停留 `160ms`（或快速上甩）：自动弹出
- **拖拽直出**：按住任意图片、文件、文本或链接卡片直接拖入微信、飞书、Figma、浏览器或资源管理器
- **截图离线 OCR**：基于 Windows 原生 `Windows.Media.Ocr` 后台索引截图内中英文文字，支持直接搜索与一键复制识别文字
- **智能内容卡片**：自动识别 `#HEX` / `RGB` 色值（色板预览 + `Shift+Enter` 互转）、链接域名（`Ctrl+O` 浏览器打开）与 JSON 自动格式化预览
- **版本查看与在线热更新**：设置左侧常驻版本号徽章，在 **设置 → 关于与更新**（或右键托盘「检查更新」）可手动/自动检查 GitHub Releases，基于 Windows 原生 `WinHTTP` 流式下载并通过 PE 原子替换无缝热重启（自动备份数据库并保留所有便携数据）
- `Alt + 1~9`：快速选定当前页第 1~9 项并直接粘贴
- `Tab` / `Shift + Tab`：快速切换分类标签（全部 / 文本 / 图片 / 链接 / 文件 / 收藏）
- `↑` / `↓` / `←` / `→`：切换条目（支持竖向列表与横向 4 卡瀑布流）
- `Enter`：复制或直接粘贴选中项并收起
- `Shift + Enter`：按内容类型转换复制（纯文本 / Markdown 链接 / 文件路径 / HEX↔RGB 色值）
- `Ctrl + P` / `Ctrl + D` / `Ctrl + O` / `Ctrl + ,`：固定 / 收藏 / 浏览器打开链接 / 打开设置
- `Space`：搜索为空时切换放大预览（悬停图片也会自动弹出预览并支持滚轮缩放）
- `Esc`：分步退出（关闭预览 → 清空搜索 → 退出批量模式 → 收起胶囊）

## 数据与隐私

- 暂停或排除来源时跳过采集。关闭预览或收起面板会重新隐藏手动解锁的敏感内容。
- 可选加密覆盖外置正文、富文本、图片和缩略图。数据库及其快照仍可能包含普通文本预览、搜索词、路径和其他元数据。请按敏感数据保管整个数据目录。
- 自动快照只保存 SQLite 数据库。恢复时会检查引用的正文、图片和富文本文件是否存在。缺少可用快照时保留原库并报告错误。迁移或独立备份时请在退出程序后复制完整数据目录，注意 DPAPI 密钥受 Windows 用户环境约束。

## 发布产物（GitHub Releases）

每次正式版本（`v*` 标签）均由 GitHub Actions 自动构建并同时提供两种 Windows x64 产物：
- **`ClipIsland-<version>-win-x64.exe`**：单文件独立可执行程序，下载即可直接运行，也供应用内热更新直接高速下载。
- **`ClipIsland-<version>-win-x64-portable.zip`**：便携版压缩包，内含 `clipisland.exe`、`Launch-Portable.bat` 与说明文档。

### 更新来源与旧版升级

应用和 `scripts/update-release.ps1` 依次检查以下来源，成功后停止，不需要登录 GitHub。

1. 下载 [latest.json](https://github.com/xiaomaolu/clipisland/releases/latest/download/latest.json)，读取版本、文件名、大小和 SHA-256。校验失败时停止安装。
2. 旧发布没有清单或清单不可用时，读取 [最新发布页](https://github.com/xiaomaolu/clipisland/releases/latest) 的跳转目标。应用检测到新版本后先确认 EXE 存在，也支持仅有 ZIP 的历史版本。便携脚本只选 ZIP。此路径没有清单提供的哈希值。
3. 前两种方式均不可用时，调用 GitHub Releases API。三个来源都依赖 GitHub 的网络可用性。

旧客户端仍可通过原有 API 识别相同命名的 EXE 和便携 ZIP。若旧版已被限流，可等额度恢复，或从发布页手动下载一次。请先退出程序，保留原数据目录及启动参数，只替换程序文件。仓库内的便携升级脚本支持 `-CheckOnly` 只读检查。

发布时先更新工作区版本和锁文件，推送与编译版本一致的 `v主版本.次版本.补丁号` 标签。工作流自动生成清单、校验两个附件，再将它们发布到同一个 Release。

## 图标、字体与致谢

- **图标系统**：灵动岛主界面与设置侧边栏的矢量图标体系取自开源图标库 **[Kubai Icons](https://icons.kubai.design/)**（[kubai087/kubai-icons](https://github.com/kubai087/kubai-icons)，Line 风格，MIT License），并在原生 Direct2D `ID2D1PathGeometry` 引擎中直接矢量渲染。部分 Line 图标路径包含或衍生自 [Lucide](https://lucide.dev)（ISC License）及 [Feather](https://feathericons.com)（MIT License）。
- **内嵌字体（零安装内存加载）**：通过 Windows DirectWrite `IDWriteFactory5` 内存加载三款 SIL Open Font License 1.1 开源可变字体，并针对深色透明玻璃与浅色界面分别调优 DirectWrite 灰度抗锯齿与对比度：
  - **[Inter](https://rsms.me/inter/)**（SIL OFL 1.1）：拉丁字母、数字与界面符号
  - **[Noto Sans SC](https://fonts.google.com/noto/specimen/Noto+Sans+SC)**（SIL OFL 1.1，含完整 20,992 常用/繁简汉字及 `400–700` 连续可变字重）：中文界面与内容渲染
  - **[JetBrains Mono](https://www.jetbrains.com/lp/mono/)**（SIL OFL 1.1）：代码、JSON、色值与文件路径等宽渲染
