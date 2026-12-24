# macOS 本地表单断点恢复

适用于已学习且验证通过的窗口表单。需要配套的 pilot-agent、pilot-cli 和 macOS 原生宿主。默认关闭。Windows、远程邀请、整屏坐标、附图、修复技能及替换按钮均不支持这条恢复路径。

## 使用

```sh
pilot-agent TASK.json MODEL.json --skills ./skills VALUES.json \
  --anchor label Workspace --request-id form-20261224-001 \
  --recover-fields --write --window 42

pilot-agent --skills ./skills --request-status form-20261224-001
```

第一次执行和中断后重新调用都用同一条任务命令。系统不会自行重启进程。常驻进程的 auto 请求可带 `"request_id":"form-20261224-001","recover_fields":true`。查询使用 `{"op":"request_status","request_id":"form-20261224-001"}`。状态查询只读技能库，不启动模型或桌面会话。无需开启 SQLite 长期记忆。

| 状态 | 含义 |
|---|---|
| not_found | 没找到这个请求的记录。请检查技能目录和 ID。 |
| busy | 记录正在使用或无法取得读锁。 |
| prepared | 有完整的恢复标识，尚未记录任何派发意图。 |
| fields_pending_verification | 可能写过字段。原命令可重新核对，字段不符会停止。 |
| button_unconfirmed | 可能按过按钮。禁止续做，需要查看应用业务结果。 |
| receipt_verified | 之前看到了指定的界面回执。业务是否生效仍取决于回执的设计。 |
| unconfirmed | 旧版占位标记、普通去重标记或无法解析的记录。需要人工检查。 |

## 如何处理不确定性

- 只有成功匹配已学技能的回放才会建立可恢复检查点。没有匹配时仍按 `--skills` 的原规则学习，首次学习中断不允许自动续做。需要禁止学习时，可传不存在的模型配置路径。
- 每个请求在技能库的 `.requests` 目录占用一个文件。一次只有一个持锁的进程可以派发。文件包含摘要和操作类型标记，摘要绑定窗口 PID、进程启动时间、窗口 ID、标题、任务、技能内容、版本和参数。字段值不以明文写入检查点。请使用可信私有目录，保留检查点，不要编辑、回滚或同步覆盖这些文件。
- 每次写前先落盘意图。恢复时每个已记录字段都要重新观察、鉴权和只读比对。原生宿主只返回是否匹配，不回传现有文本。每次比较会消耗当前帧。通过后在后续写入前再次核对。窗口移动不改变身份，每帧仍校验当前几何信息。报告中的 verified_fields 和 verified_without_write 可区分核对与实际写入。
- 字段为空、内容已改、系统自动格式化、不能安全读取或目标身份变化时，停止操作。写入意图刚落盘但宿主尚未执行时也可能停手。密码框不参与恢复。对任何已记录按钮意图都不补发，即使第一次点击没有到达。应用可能已显示完成，这时重试返回 already_satisfied。它不会把一次未知的历史提交改成确定成功。
- 默认的 `--request-id` 仍只做去重。没有稳定业务 ID 就无法跨进程识别同一操作。不要用新 ID 规避不确定的提交结果。

## 复测

2026-12-24 在 Mac 上用两字段和三字段表单验证，共 16 项。写入后丢回执或强杀进程的 10 项都核对后完成，按钮执行后中断的 4 项各只提交一次，应用改写字段的 2 项均停止且没有提交。恢复阶段均未配置模型。Linux 模拟测试的 48 个场景分别重复 5 次，240 次均符合预期，含应当拒绝的场景。

[原始操作序列与测试汇总](field-recovery-2026-12-24.json)包含二进制 SHA-256。Linux 使用持久化模拟应用，Mac 使用 AppKit 测试应用和真正的 AX 控件。每次重启都重新开 CLI，保留应用进程。仅用本地测试数据，不操作外部业务系统。

```sh
cargo build --release --locked -p pilot-agent --bins
python3 -B pilot-agent/tests/recovery_fields.py target/release/pilot-agent --repeat 5 --jobs 5
python3 -B pilot-agent/tests/request_status.py target/release
python3 -B pilot-agent/tests/resident_recovery.py target/release
```

Mac 使用 [Fixture.swift](../tests/flows/Fixture.swift) 编译测试窗口，先用 [mac_task_memory.py](../tests/flows/mac_task_memory.py) 创建技能库和测试参数，再在同一测试环境运行下列命令。BIN_DIR 需要包含本次编译的三个程序及原生宿主。

```sh
python3 -B mac_recovery.py "$BIN_DIR" "$PREVIOUS_OUTPUT" "$FIXTURE_APP"
```

[mac_recovery.py](../tests/flows/mac_recovery.py) 在真实宿主执行成功后截断回复或强杀测试用的 pilot-agent。每项再启动两次，核对代理记录的操作、应用自己的提交日志、最终字段以及检查点状态。冲突由应用主动修改第一个字段模拟。计时含测试代理和重启，不能当作日常操作延迟。未覆盖断电、应用重启后的续做、真实网站或其他桌面产品。
