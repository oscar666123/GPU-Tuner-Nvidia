# v0.2.0 原生 Rust 版验证

在带 Windows SDK 的 MSVC Rust 环境中执行以下命令。前两条只需构建工具，第三条会读取本机 NVIDIA 显卡。

```powershell
cargo test --manifest-path src-tauri/Cargo.toml --locked --features test-harness
cargo clippy --manifest-path src-tauri/Cargo.toml --locked --features test-harness --all-targets -- -D warnings
cargo test --manifest-path src-tauri/Cargo.toml --locked --features test-harness hardware_read_only -- --ignored --nocapture
cargo build --manifest-path src-tauri/Cargo.toml --locked --release
```

原生窗口测试从 EXE 资源创建五个页面，操作真实复选框、滑块和编辑框，检查切卡后旧数据的处理。后台测试覆盖单卡卡顿、多卡隔离、关闭后迟到的温度、阈值边界、冷却时间、配置兼容和日志分页。驱动写入路径使用模拟结果验证。

只读硬件测试按 UUID 检查遥测和能力查询，在一次无效 UUID 读取后重建 NVML 会话，并比较 15 次新建会话与复用会话查询的中位耗时。此计时包含驱动缓存效果。发布构建使用管理员清单，普通权限的测试清单仅用于 debug 测试。

### 本次界面优化验证

- 19 项常规测试及 1 项 RTX 5070 Ti 只读测试通过。新增覆盖图表定位、进度条边界、缺失功耗、遥测过期、后台消息唤醒，并检查温控草稿和有效值的分离。
- 用模拟数据渲染五个原生页面，检查标签、进度条、时间轴、按钮和输入框。README 中的截图来自模拟数据。
- 格式检查、Clippy 严格检查、独立版 Release 构建通过。未执行真实调参、超温恢复或安装包更新。

### 上一版原生界面验证结果

- 16 项测试通过，包含 RTX 5070 Ti 只读检查（NVML 能力、时钟档位和 NVAPI P0 偏移范围）。15 次连续温度读取的中位耗时为每次新建会话 15.65 ms，复用会话 1.1 µs。应用仍按约 1 秒间隔采样。
- 以 debug 测试清单启动界面，逐页截图核对主题、页签高亮、统计卡片、图表悬停标记和日志列对齐。
- x64 GUI 发布 EXE 为 787,456 字节。已从 PE 资源核对管理员清单、图标、主窗口和五个页面。
- MSI 中的 EXE 与独立版 SHA-256 一致。本次环境无法使用 Windows Installer 服务，MSI 在跳过 ICE 后链接，安装和卸载流程尚待实机验证。NSIS 编译器在本机受限环境启动时返回 Windows 错误 623。

## v0.1.8 历史记录

### 修复验证记录（2026-09-15）

## 本次修复

| 审查项 | 实现 |
| --- | --- |
| DLL 加载 | 通过 Windows 系统 API 获取 System32，使用绝对路径和受限依赖搜索加载 NVIDIA DLL。 |
| 显卡身份 | 配置和写入请求携带 UUID；通过 NVML 按 UUID 直接获取目标句柄并解析索引。NVAPI 按唯一 PCI bus 匹配，遇到多卡同 bus、非零 domain 或身份缺失时停止回退写入。 |
| 温控生命周期 | App 常驻、逐卡独立监控启动时识别的 GPU；页面切换保留监控和每卡冷却时间。5 秒超时告警后隔离挂起请求，等待真实调用结束期间保持每卡最多一个在途操作。温度读取独立于显存、功耗等遥测。 |
| 恢复结果 | 五项分别记录成功、失败和确认的 unsupported 跳过；核心与显存偏移分别回退、分别报告。 |
| 切卡失败 | 切卡清除能力和勾选状态，以 UUID 校验初始化状态，拒绝旧请求结果和旧参数提交。 |
| 温度阈值 | 草稿与有效阈值分离，仅接受 60–95 的有限整数。 |
| 日志失败 | 操作保留原始结果，日志错误进入有界警告队列并单独显示。 |
| 配置持久化 | 同目录临时文件、写完刷新、Windows 原子替换；失败保留原文件。 |
| 驱动调用 | 一次应用复用一份能力快照及驱动实例，先验证全部请求字段；驱动操作移到工作线程，同一卡的写入操作串行化，其他卡拥有独立锁；Windows 全局命名互斥量限制应用为单实例。 |
| 日志规模 | 约 1 MiB 轮转并保留一份备份，读取每个文件末尾最多 1 MiB，页面每次最多 200 条。 |

## 自动验证

```powershell
npm test
npm run build
cargo test --manifest-path src-tauri/Cargo.toml --features test-harness --offline
cargo clippy --manifest-path src-tauri/Cargo.toml --features test-harness --offline --all-targets -- -D warnings
```

- 前端 13 项测试通过：阈值边界、多卡冷却、迟到读取、失败重试、单卡读取失败隔离、切卡失败、旧配置重新绑定。
- Rust 11 项自动测试通过：PCI 枚举顺序变化及歧义、部分恢复失败、unsupported 跳过、配置原子替换失败保护、旧配置兼容、日志轮转分页及错误警告。
- 前端构建与 Rust 严格静态检查通过。
- 正式 EXE 构建通过（`cargo build --manifest-path src-tauri/Cargo.toml --release --features tauri/custom-protocol --offline`），内嵌前端资源；已检查产物保留 `requireAdministrator` 启动清单。
- `test-harness` 仅用于 debug 测试构建，测试程序使用普通用户清单；正式构建保留管理员清单，release 构建会拒绝此测试特性。

## 硬件只读验证

```powershell
cargo test --manifest-path src-tauri/Cargo.toml --features test-harness --offline hardware_read_only -- --ignored --nocapture
```

v0.1.8 本机 RTX 5070 Ti 验证通过：可信 DLL 加载、UUID 往返解析、PCI bus 1 映射、温度查询（当时 30 C）和能力探测。硬件设置写入及实际超温场景尚未执行。多卡重排与歧义由模拟测试覆盖。

## 使用变化

- 旧配置保留可读。使用时选择目标 GPU、加载并复核参数，再保存一次以绑定 UUID。
- 温控在应用打开期间工作，覆盖全部已识别显卡。退出应用后监控停止；应用运行时插入的新显卡需要重新启动应用识别。
- 每秒分别调度各卡检查，已有在途请求的显卡保持等待。成功恢复的冷却为 30 秒，失败重试间隔为 5 秒。
- 自动温控和 Safety 页手动检查使用独立的超温恢复入口，保留现有功耗限制；Tuning 页手动恢复默认值继续恢复出厂功耗限制。
- 补充 App 到 Safety 的集成测试，以及挂起读取、挂起恢复、迟到结果、后台日志挂起、跨进程互斥和逐卡写锁测试。
- 原有独立功耗/偏移 IPC 写入入口合并至 `apply_tuning`，所有调参请求都需要 UUID。

## 额外发现的依赖告警

`npm audit` 报告原有依赖链中的 6 个包有告警：4 高、2 中。包为 Vite、esbuild、PostCSS、nanoid、Browserslist、baseline-browser-mapping。此次 lockfile 仅新增 React 测试依赖；以上包保持原版本。

这些告警主要涉及开发服务器、构建输入处理和资源耗尽；具体可利用性取决于调用路径。本轮修复范围为审查列出的 10 项。后续应单独升级构建工具链并验证兼容性。
