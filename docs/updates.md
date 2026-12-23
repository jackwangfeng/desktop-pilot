# DesktopPilot 桌面更新

Windows x64 和 Apple Silicon Mac 启动时最多每 24 小时检查一次。在「关于 DesktopPilot → 检查更新」可以随时手动检查或关闭启动时检查。默认不自动下载，开启「自动下载更新」后，后台检查只会缓存校验通过的安装包。下载使用 HTTPS，不发送设备 ID、连接记录、密码或邀请。

- Windows 确认下载后，系统自带的 `tar.exe` 将 ZIP 解压到当前用户专用的独立版本目录，资源管理器定位到 `DesktopPilot.exe`。请从托盘退出旧版，再双击运行新程序。旧目录和快捷方式不会自动改写。
- Mac 确认下载后打开 DMG，请退出 Dock 中的旧版，再拖到「应用程序」并替换。安装包的 Developer ID 签名和 Apple 公证独立于更新签名，临时签名仍有重新授权的可能。
- 更新不会自行退出正在共享的应用。手动退出会中断共享，请在有其他连接方式或能现场操作时切换。设置与下载缓存在 `.desktop-pilot/updates`，Windows 位于 LOCALAPPDATA，Mac 位于用户主目录。Windows 解压出的目录可能是当前运行目录，请勿直接删除。

## 发布

1. 构建前同时增加三段版本号和构建号，并保持 `viewer/pubspec.yaml` 与 `viewer/lib/pilot_about.dart` 一致。已发布版本不覆盖、不换包。
2. 从已验证的构建产物准备 `DesktopPilot-Windows-x64-<版本>.zip` 和 `DesktopPilot-macOS-arm64-<版本>.dmg`。ZIP 应包含 `DesktopPilot/DesktopPilot.exe` 和完整依赖。
3. 在持有本项目发布密钥的受信签名机上安装 Python 3 的 `cryptography` 包。执行 `python3 scripts/sign-update.py /mnt/data /mnt/data/desktop-pilot-update.json`。私钥仅保留在签名机 `~/.desktop-pilot-release/ed25519.key`，目录和文件权限分别为 0700、0600。切勿将私钥复制到仓库、构建产物、日志、网站或共享机器。
4. 先将两个安装包发布到 `https://desktop.zzss.fun/downloads/`，回读并核对大小和 SHA-256 后，再原子发布同目录下的 `desktop-pilot-update.json`。清单应禁用长期缓存，三个文件都应直接返回 200，客户端拒绝跳转。

清单包含经 Base64 编码的 JSON 原始字节和 Ed25519 签名。客户端通过 Rust ring 和内置公钥 `live-core/src/update-key.b64` 先验签，再取当前平台固定包名。客户端同时比较当前版本、已见最高版本及构建号，拒绝回滚或同版本更换包哈希。下载先进入临时目录，按签名中的大小限制写入并核对 SHA-256，缓存也会重新校验。首次访问无法发现服务器隐藏了更高版本，清除本地设置会丢失历史最高版本。安装同一版本时，更新检查不能替代对当前已安装文件的完整性审计。

`--initialize` 是全新发行线的一次性密钥初始化操作，遇到已有公钥或私钥会拒绝。正式部署需妥善保管离线备份。新公钥需要通过旧密钥验证的版本或独立可信安装包引入，同时更新签名验证测试样本。

## 离线测试

- `python3 tests/test_update_signing.py` 在临时用户主目录和临时项目中生成独立测试密钥。
- `cargo test --locked -p pilot-core --lib update::tests` 检查生产公钥对固定测试字符串的签名和篡改拒绝。
- `cd viewer && flutter test --no-pub test/update_release_test.dart test/about_test.dart` 检查版本、缓存、错误签名、平台隔离、下载长度、替换、截断、回滚和关于界面。
