# Windows 虚拟显示驱动采集可行性

2026-12-22，DesktopPilot 0.15.31。建议先在隔离的 Windows 虚拟机验证驱动直接交帧。现有桌面继续使用 DXGI。没有安装驱动、切换主屏、调整签名策略或修改共享权限。

## 两种用法

- 只需要无头桌面和自定义分辨率时，可用已有虚拟显示驱动创建屏幕，DesktopPilot 照常枚举、选择和采集。新增扩展屏不会自动包含原主屏上的窗口。复制模式、切换主屏和迁移窗口各自需要单独验证。
- 要验证低延迟，应从 IddCx 交换链接收该虚拟输出的桌面帧。[微软模型说明](https://learn.microsoft.com/en-us/windows-hardware/drivers/display/indirect-display-driver-model-overview)介绍了 UMDF 驱动及 Session 0 边界。[微软示例](https://github.com/microsoft/Windows-driver-samples/tree/main/video/IndirectDisplay)提供接帧循环。[VirtualDrivers 的具体版本](https://github.com/VirtualDrivers/Virtual-Display-Driver/blob/dc71c439285e29959c10c7597387a713bebdb42d/Virtual%20Display%20Driver%20(HDR)/MttVDD/Driver.cpp#L3487-L3555)在成功路径释放表面后通知完成，没有向 DesktopPilot 交帧。装上该驱动仍需另行采集。

## 两机实测

117 的 PnP 设备为 Red Hat QXL，驱动 10.0.0.21000，Windows 11 Pro 26200。DXGI 主输出对应 Microsoft Basic Render Driver，另有同名无输出适配器。62 主输出对应 AMD Radeon Graphics。两机均为 2560 × 1440。117 的 QueryDisplayConfig 活动路径报告 64/1 Hz，WMI 报告 1 Hz。两者都不能当成实测帧率。[DXGI 枚举说明](https://learn.microsoft.com/en-gb/windows/win32/direct3ddxgi/d3d10-graphics-programming-guide-dxgi)解释了 Basic Render Driver 及软件标志的差异。D3D11 创建成功不能证明有独立硬件加速。

在交互式 Windows 会话运行 `display_probe.exe` 可读取拓扑。加 `--bench` 测试有输出的适配器。仓库构建命令为 `cargo build --release --locked -p pilot-windows --example display_probe --target x86_64-pc-windows-gnu`。默认输出 JSON，耗时单位为微秒。每组两张预填 BGRA 纹理交替，预热 10 次，测量 101 次。逐行比对在计时外执行。

| 机器和区域 | 提交复制到 Map 返回，中位 / P95 ms | 含 CPU 拷贝和 Unmap，中位 / P95 ms |
|---|---:|---:|
| 117 全屏 | 6.704 / 7.325 | 10.518 / 11.529 |
| 117 单块 640 × 480 | 0.742 / 0.868 | 0.995 / 1.207 |
| 62 全屏 | 1.402 / 1.575 | 2.801 / 3.299 |
| 62 单块 640 × 480 | 0.228 / 0.285 | 0.337 / 0.399 |

这里测的是已就绪纹理的同设备复制。局部组仅取左上角一块，未模拟碎片变化。没有桌面合成、驱动回调、跨进程交付、格式转换或编码。不能从 [0.15.31 的 52.92 ms](latency.md) 中直接减去两组差值。当前 DXGI 路径已有局部 RGB 转换，仍需等待 MapDesktopSurface。需验证在映射前限制复制区域能省多少等待。

## 原型与验收

1. 在可还原的测试虚拟机中保留 QXL 控制台，另加一个虚拟输出。使用 WDK 及 UMDF 薄驱动，Rust 继续负责共享、编码和权限管理。记录实际分配的渲染 LUID，[指定渲染适配器](https://learn.microsoft.com/en-us/windows-hardware/drivers/ddi/iddcx/nf-iddcx-iddcxadaptersetrenderadapter)只表达偏好。发布需按[微软签名要求](https://learn.microsoft.com/windows-hardware/drivers/dashboard/driver-signing-offerings)单独处理，勿给日常使用的系统开启测试签名。
2. 读取 [IddCx 帧元数据](https://learn.microsoft.com/en-us/windows-hardware/drivers/ddi/iddcx/ns-iddcx-iddcx_metadata)，合并移动和变化区域。将源纹理复制到驱动自有缓冲区，在命令提交后按[接口约定](https://learn.microsoft.com/en-us/windows-hardware/drivers/ddi/iddcx/nf-iddcx-iddcxswapchainfinishedprocessingframe)通知完成。不能让驱动等待网络。先实现双缓冲 CPU 路径，评估同适配器共享纹理的收益。
3. 只向匹配会话和授权输出的本地服务交付，限制缓冲区访问权限。锁定、会话变化、受保护内容和显示模式变化时停止交付旧像素，清空缓存，按现有授权重新验证。丢增量时合并遗漏区域或强制全帧。回退只能使用同一授权显示器，不能自动共享其他屏幕。
4. 固定分辨率、刷新率和负载，在同一虚拟输出交叉比较普通 DXGI 与驱动直接交付，再与原 QXL 路径对照。分别计时移动到驱动收帧、收帧到 Rust 可读、编码、查看端可见。同时记录 P95、更新间隔、CPU 和丢帧。测拖窗、滚动、视频、空闲、断线重连和切换分辨率。若到驱动收帧已很慢，优先调查虚拟机桌面合成和渲染设备。

## 首次原型实测

已完成[隔离虚拟机的驱动实测与复现说明](../windows-agent/idd-lab/README.md)。同一虚拟屏局部更新的 DXGI / 驱动直读中位数分别为 7.382 / 6.870 ms，P95 为 10.827 / 12.004 ms。另有 259 帧通过 Rust 编解码逐像素核对。本文前面的未安装说明指最初的两机检测，后续驱动仅安装于临时开发虚拟机。
