# DesktopPilot IddCx 实验原型

2026-12-22。在临时 Win11 开发虚拟机里测试了一个虚拟输出、一个管理员读取进程。原有显示器保持主屏。虚拟屏 2560 × 1440，系统报告 144 Hz，使用 Microsoft Basic Render Driver。实验没有测实际刷新率。驱动只用于隔离测试环境，未打入正式版。这个虚拟机和 117 的渲染环境、驱动和负载不同。

## 早期对照（固定 Sleep，驱动 0.1.0.0）

测试窗口在固定位置更新 320 × 240 区域。每次 GDI BitBlt 前记录 QPC，图中有颜色和唯一编号。两条路径都将像素复制到进程内，再记录结束时间，并在计时外验证整个区域的 RGB。每个编号只取首个有效样本。桌面合成时间包含在内。原始时间保留在 read、move 文件，延迟单位 ms。

| 路径 | 匹配数 | 中位 | P95 | 可见于内存的更新间隔中位 | 间隔 P95 |
| --- | ---: | ---: | ---: | ---: | ---: |
| DXGI 读取已知区域 | 500/500 | 7.382 | 10.827 | 34.094 | 42.043 |
| 驱动传入 Rust | 500/500 | 6.870 | 12.004 | 29.188 | 40.186 |

顺序为 DXGI、驱动、驱动、DXGI，每次 250 个编号。两边均保留已加载的虚拟驱动。DXGI 直接从映射表面读取已知区域，驱动依赖系统变化范围，Rust 将实际收到的区域合并到本地 BGRA 帧。测试程序每次绘制后 Sleep(24)，没有固定提交频率。读取端的计时精度设置、绘制调度和虚拟机负载可能影响更新间隔。只能据此判断小块更新的典型耗时接近。没有测原主屏、全屏滚动、真实输入、网络或查看器。不能与 117 的 52.92 ms 直接相减。

单独运行 `idd_reader.exe --roundtrip`，259 帧通过 pilot_core::Session 和 pilot_web::Decoder 做了无损编码解码，并对完整画面逐像素验证，其中包含全部 250 个测试编号。此轮不计入性能对照。非提升进程读取返回 Windows 错误 5。设备卸载后原显示适配器正常，读端报告无设备。已清理临时虚拟机和隔离网络。

## 重建

1. 在仓库根目录执行 `python windows-agent/idd-lab/prepare.py target/idd-src`。它下载并校验[微软示例](https://github.com/microsoft/Windows-driver-samples/tree/bc620750290b6bd463a8168ade5e54255ab9cac7/video/IndirectDisplay)，在目标目录生成修改后的 MS-PL 源码、许可证和 INF。使用独立目录，生成件不属于本仓库的 Apache 2.0 源码。
2. 使用 VS 2022 Build Tools v143、SDK 10.0.26100.0 和 [Microsoft.Windows.WDK.x64 10.0.26100.6584](https://www.nuget.org/packages/Microsoft.Windows.WDK.x64/10.0.26100.6584)。解压 NuGet 包，执行 `target\idd-src\build.cmd C:\path\to\wdk\c`。生成仅用于实验的未签名 DLL、INF 和 CAT。仅在受控、可销毁的测试虚拟机中按微软测试签名流程验证。没有附带证书、私钥或安装程序。不要安装在日常电脑上。
3. 按仓库 Windows 工具链配置运行 `cargo build --release --locked -p pilot-windows --target x86_64-pc-windows-gnu --example idd_reader`。在已配置测试设备的虚拟机里以提升权限运行 12 秒。用 MinGW GCC 编译 marker.c 链接 gdi32，dxgi_marker.c 链接 d3d11、dxgi 和 dxguid。测试仅适用于一个副屏且该副屏为 2560 × 1440 的实验机。不要让其他窗口遮住测试图案。
4. 每次运行读端约一秒后启动 marker.exe。保留双方标准输出，测试包内执行 `python score.py results` 复核汇总。第 8、11 组使用 dxgi_marker，第 9、10 组使用 idd_reader。第 12 组独立验证编解码。

## 实现边界

[IddCx](https://learn.microsoft.com/en-us/windows-hardware/drivers/display/indirect-display-driver-model-overview) 交付虚拟输出。frame.h 在交换链回调中提交区域复制，通知完成后再映射。单个内存槽维护完整 BGRA 画面，读端回传已接收的时间戳。0.1.0.1 从上一次完整交付起合并所有未读区域，首帧、未知基准、尺寸变化和重连回退为全图。读端起始申请 512 KiB，按返回头部调整重试容量，常用区域预留上限 4 MiB。受保护表面和映射错误清除缓存。INF 限制系统和本机管理员读取。

原型依赖单设备、单会话和单读端。尚未实现生产所需的授权会话绑定、锁屏与用户切换隔离、受保护内容端到端验证、多屏路由、跨进程 GPU 共享和故障恢复。用户态驱动仍有全帧和锁等待成本。正式接入前应先补生命周期及会话隔离，验证大范围移动和拥塞时的 P95，再决定是否启用直读。普通虚拟显示加既有 DXGI 是需要保留的基线。

## 定频实验

在未锁屏的交互会话里运行。把生成的三个程序放在同一个目录。测试会显示一个始终置顶的图案，不记录屏幕图像。只测实体机主屏 DXGI 时可省略驱动及 idd_reader.exe。用新的输出目录保存每一轮。

```powershell
.\run-rates.ps1 -Bin .\bin -Display primary -Output .\physical
.\run-rates.ps1 -Bin .\bin -Readers dxgi,idd,codec -Output .\virtual
python rates.py .\virtual
.\bin\idd_reader.exe --synthetic
```

文件名前缀 m 表示绘制时间，r 表示读端记录。d、i、c 分别代表 DXGI、驱动直读和驱动加同步无损校验。s 是 320 × 240 的色条更新，L 在 960 × 640 内移动 650 × 384 的模拟窗口。帧率参数是提交目标。每次按 QPC 绝对时间调度 250 次，提交前记时。只计首个符合颜色、编号和时间顺序的完整标记区域。漏掉的编号可能被系统合并。DXGI 已知图案位置，驱动按系统损伤区域复制，双方工作量可能不同。

`rates.py` 计算最近秩分位数。延迟从 BitBlt 前到读端内存可用，间隔取相邻有效编号到达时间差。c 组额外计入图像转换、编码、序列化、解码及逐像素核对，适合验证正确性。独立的 `--synthetic` 可在无桌面的 Windows 会话运行，输出宽、高、编号、编码微秒和解码微秒。该项只计颜色转换到解码完成，排除图案生成、首帧和逐像素校验。详见[测试结果](rates.md)。
