# ClipIsland — Windows 原生灵动岛剪贴板管理工具

原生 Rust + Win32 + Direct2D/DirectWrite + SQLite WAL/FTS5 实现，**零 Electron / 零 WebView2 主界面依赖**，本地优先、低内存常驻。

## 架构概览

```text
clipisland/
├── crates/
│   ├── clipisland-core/   # 跨平台可测核心引擎
│   │   ├── model.rs       # 数据模型、查询与性能指标
│   │   ├── config.rs      # PRD 默认配置、边界校验与便携模式路径
│   │   ├── normalizer.rs  # CF_HDROP > Image > Rich > Text/URL 归一化与缩略图
│   │   ├── search.rs      # 中文 bigram + ASCII 前缀 FTS5 分词器（支持 2 字中文检索）
│   │   ├── storage.rs     # SQLite WAL + FTS5 + 外置 Blobs/Thumbs + 分类限额淘汰 + 3 份自动备份恢复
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
│               └── island_window.rs   # 非激活置顶 HWND + Direct2D 灵动岛与右侧预览渲染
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
- `Space`：开关右侧放大预览浮层
- `Esc`：先关预览，再收起为顶部胶囊
