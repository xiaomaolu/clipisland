# ClipIsland — Windows 原生灵动岛剪贴板管理工具

原生 Rust + Win32 + Direct2D/DirectWrite + SQLite WAL/FTS5 实现，**零 Electron / 零 WebView2 主界面依赖**，本地优先、低内存常驻。

## 自定义顶部触发

在托盘菜单或展开面板中打开 **设置 → 顶部触发**。更改立即生效，旧配置保留原来的触发范围和停留时间。

![ClipIsland 顶部触发设置](docs/trigger-settings.png)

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

## 架构概览

```text
clipisland/
├── crates/
│   ├── clipisland-core/   # 跨平台可测核心引擎
│   │   ├── model.rs       # 数据模型、查询与性能指标
│   │   ├── config.rs      # PRD 默认配置、边界校验与便携模式路径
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
- `Ctrl + Shift + V`：呼出 / 收起灵动岛
- `Ctrl + Shift + Alt + V`：暂停 / 恢复剪贴板记录
- 鼠标移至屏幕顶部 `6px` 热区停留 `160ms`（或快速上甩）：自动弹出
- `↑` / `↓`：切换条目（带提前滚动上下文）
- `Enter`：复制选中项并自动收起
- `Shift + Enter`：按内容类型复制纯文本、Markdown 链接或文件路径
- `Space`：搜索为空时切换预览浮层
- `Esc`：先关预览，再收起为顶部胶囊

## 数据与隐私

- 暂停或排除来源时跳过采集。关闭预览或收起面板会重新隐藏手动解锁的敏感内容。
- 可选加密覆盖外置正文、富文本、图片和缩略图。数据库及其快照仍可能包含普通文本预览、搜索词、路径和其他元数据。请按敏感数据保管整个数据目录。
- 自动快照只保存 SQLite 数据库。恢复时会检查引用的正文、图片和富文本文件是否存在。缺少可用快照时保留原库并报告错误。迁移或独立备份时请在退出程序后复制完整数据目录，注意 DPAPI 密钥受 Windows 用户环境约束。
