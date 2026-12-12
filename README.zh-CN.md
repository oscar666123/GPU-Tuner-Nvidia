# GPU Tuner

<img src="assets/gpu-tuner-icon.png" alt="GPU Tuner 图标" width="180" />

GPU Tuner 是 **oscar666123** 开发的 Windows 应用，用于监控 NVIDIA GPU 并安全应用常见调参项。

English documentation: [README.md](README.md)

## 功能

- 仪表盘每秒刷新一次。温度条以当前温控阈值为上限，功耗条以当前功耗限制为上限。无法读取的功耗数据会显示 N/A。
- 趋势图保留最近 60 次采样，显示本地时间和峰值。最右侧是最新读数，悬停可查看具体数值。采样中断达到 3 秒后清空过期读数。
- 顶栏显示当前生效的温控阈值。在 Safety 页拖动滑块或输入数值后，点击 **Set threshold** 才会生效，退出后恢复默认值。
- 每张卡独立执行温控检查，切换页面或打开确认弹窗时继续运行。过热恢复时保留当前功耗限制。
- 勾选功耗、锁频或偏移后按项应用，也可恢复所选 GPU 的全部默认设置。
- 本地 JSON 配置按 GPU UUID 绑定。留空的字段会跳过，显式填写的零偏移会写入。
- 支持查看、翻页和清空本地操作日志。

![GPU Tuner 仪表盘，使用模拟读数](assets/dashboard.png)

预览图使用模拟数据。

## 运行与构建

支持 Windows 10 和 11，需要 NVIDIA 驱动。构建需要 Rust stable、MSVC C++ Build Tools 和 Windows SDK。程序使用 Win32 控件并从系统驱动加载 NVML 和 NVAPI。

```powershell
cargo build --release --locked --manifest-path src-tauri/Cargo.toml
.\src-tauri\target\release\gpu-tuner.exe
```

独立 EXE 启动时请求管理员权限。旧版本的配置和日志可直接沿用。

需要 NSIS 或 MSI 安装包时，安装可选的打包工具并执行以下命令。

```powershell
npm ci
npm run bundle
```

安装包位于 `src-tauri/target/release/bundle/`。

## 安全说明

管理员权限用于授权发送至 NVIDIA 驱动的调参和重置命令。遥测监控保持只读。

驱动写入范围：

- **Apply：**只写入已勾选的 Power Limit、核心定频、显存定频、核心 Offset 和显存 Offset。
- **Restore All Defaults：**恢复所选 GPU 的功耗限制、锁定频率和频率偏移默认值。
- GPU 或驱动可能拒绝不支持的值，也可能将频率调整到受支持的档位。

GPU 调参可能导致系统不稳定、驱动重启、应用崩溃或短暂黑屏。每次小幅调整并验证稳定性；出现异常后使用 **Restore All Defaults** 恢复默认设置。

## 限制

- 部分 GeForce GPU 或驱动会拒绝 clock offset 写入。
- Locked clock 可能被量化到 NVIDIA 支持的频率档位。
- NVAPI Pstates20 是 fallback 路径，可能返回 `NVAPI_NOT_SUPPORTED`。

## 作者

由 **oscar666123** 创建。

## 修复与验证

详细行为变化、测试命令和已知限制见 [修复验证记录](TESTING.zh-CN.md)。
