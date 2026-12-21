# DesktopPilot ID 中继

此目录是独立的 Rust 工作区。服务默认绑定 `127.0.0.1:21127`，由 Nginx 的 `dp-relay.zzss.fun` 虚拟主机在 80 端口代理。客户端可以直接连接服务器 IPv4，并发送下列 HTTP 请求。每行以 CRLF 结束，最后追加一个空行。

```http
GET /dp1 HTTP/1.1
Host: dp-relay.zzss.fun
Connection: Upgrade
Upgrade: desktop-pilot
```

收到 101 并完整读取响应头后，共享端发送 `DP1 HOST 123456789\n`。ID 是首位非零的九位数字。成功后收到 `READY\n`，最多等待 45 秒，超时应重新注册。查看端使用另一条连接执行同样的升级，随后发送 `DP1 JOIN 123456789\n`。双方分别收到 `OK\n` 后即可直接进行双方之间的 TLS 握手。未知 ID、重复占用或格式错误会返回 `ERR\n` 或断开。任一端断开后释放该 ID。客户端应为网络失败设置重试退避。

中继可观察 ID、地址、时间和传输大小，注册和配对头是明文。配对不提供身份保证，ID 可能被抢占。客户端仍须核对共享者证书身份并使用端到端加密后再发送凭据和画面。中继不主动向指定地址拨号，也不解析配对后的数据。未经账户认证的两个客户端仍可配对转发任意字节，应监控带宽使用，公网运营前建议增加注册授权和流量配额。

## 多路配对

0.15 版共享端使用 `DP2 HOST 123456789 0123456789abcdef\n`，同一次共享用随机生成的 16 位十六进制分组标识预注册 4 条连接。每条连接独立等待一台查看器，配对结束后单独补充。分组标识只用于避免不同共享端的注册互相覆盖，以明文传输，不具备认证作用。旧版 DP1 HOST 保留单连接限制。查看端仍使用 DP1 JOIN，配对后照常验证 TLS 与登录凭据。

## 部署与测试

在本目录运行，要求本地已有 Rust 的 x86_64-unknown-linux-musl 构建目标，服务器使用 systemd、Nginx 且已加载 `/etc/nginx/conf.d/*.conf`。部署脚本适用于首次安装，需要可管理服务的 SSH 账号。遇到已存在的同名文件会停止。

```sh
cargo test --locked
cargo clippy --locked --all-targets -- -D warnings
bash deploy.sh relay-host
python3 smoke.py 203.0.113.10
ssh relay-host 'systemctl status desktop-pilot-relay --no-pager'
```

启动配置将服务限制在 128 MiB 内存、150 个任务、一个 CPU 的计算配额和 256 个文件描述符内。进程最多接收 96 条连接。Nginx 按源地址限制到 24 个并发连接，平均每秒 6 次请求，突发额度为 12 次。已配对的连接双向都无数据达 150 秒时关闭。中继关闭访问日志，系统级错误日志仍可能包含来源地址。

升级二进制时使用临时文件和原子重命名，再重启 `desktop-pilot-relay.service`。重启将中断活动会话。卸载时先移除专属的 `/etc/nginx/conf.d/desktop-pilot-relay.conf`，测试 Nginx 配置并平滑重载，再停用该服务，删除 `/etc/systemd/system/desktop-pilot-relay.service` 和 `/usr/local/lib/desktop-pilot-relay/desktop-pilot-relay` 并执行 `systemctl daemon-reload`。
