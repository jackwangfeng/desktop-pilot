# 规划、技能库和记忆

## 选择最短路径

Windows 和 Mac 上的短指令可用本机助手。把窗口 ID 和指令作为 JSON 交给标准输入，先预览。

```sh
printf '%s\n' '{"window":123,"text":"把城市填成深圳，然后点击预览"}' | python3 "$DP" agent --assist
```

核对动作、窗口和用户授权后，将返回的 preview 字符串加入原请求，交给 `agent --assist --write`。目标变化就重新预览。CLI 直接控制和本机助手均无需外部模型。

## 已知流程与学习

以下样例仅用于测试表单。分别保存为 task.json、values.json 和 model.json。replay 提供确定性动作，适合已有流程的首次录入。目标名、参数、授权、回执要逐项核实，勿把示例直接用于真实提交。

```json
{"goal":"Fill City with Rome then Preview","allow":{"set_text":["City"],"invoke":["Preview"]},"expect":{"role":"label","name":"Preview ready"}}
```
```json
{"City":"Rome"}
```
```json
{"provider":"replay","actions":[{"op":"set_text","name":"City","value":"Rome"},{"op":"invoke","name":"Preview"}]}
```

Mac 用 `python3 "$DP" cli --app list_windows` 后运行 `python3 "$DP" agent --inspect-window "$XID"`。核对返回的目标，把 target_key 赋给 TARGET_KEY。按设备、账号和业务隔离 LIB。锚点必须唯一，且操作完成后仍存在。

```sh
python3 "$DP" agent task.json model.json --skills "$LIB" values.json \
  --anchor label Workspace --request-id "$REQUEST_ID" --write \
  --target-key "$TARGET_KEY" --auto-window "$XID"
```

- 普通 Windows 或 Mac 本机窗口将最后一行换成 `--window "$XID"`，已授权远程窗口可使用 `--invite-stdin < "$INVITE_FILE"`，Unix 桥接用 `--socket "$SOCKET"`。网页作用域检查只适用于 Mac 路由。不要在网页路由失败后切到原生窗口写入。
- 每个业务操作生成独立的 8–128 位请求 ID，使用字母、数字、下划线或短横线。重试同一操作复用原 ID。通过 `python3 "$DP" agent --skills "$LIB" --request-status "$REQUEST_ID"` 核对记录。duplicate_request 不证明成功。
- 检查 ok、skill_mode、skill_saved、requests 及业务回执。后续改值时同步更新目标和 values。仅允许已有技能时，使用不存在的模型文件路径，未命中会停止。不要把旧参数留在备用模型计划里。
- Mac 有身份绑定的单页表单可在 --write 前显式增加 `--auto-transfer`。只接受来源唯一、控件角色、页面锚点、按钮和回执匹配的技能。内置字段别名有限。无匹配或有歧义时停止。已知对应关系可改用 `--transfer-form SOURCE.json MAP.json`，映射例如 `[["City","Destination"]]`。迁移会真实执行。
- 只在初次写入前允许 `--repair` 重新学习。可恢复字段的 Mac 原生窗口回放从首次操作就要携带 `--recover-fields` 和相同的请求 ID。不要自动重发按钮。详细协议见[任务与回放](https://github.com/jackwangfeng/desktop-pilot/blob/v0.18.0/docs/pilot-agent.md)。

## 视觉与常驻运行

先检查 `agent --capabilities`。外部模型服务必须由用户选定并具备相应数据访问权限。live_vision 的模型文件例如 `{"provider":"live_vision","port":39157,"required_label":"Pilot Test"}`。端口应指向已配置的本地兼容服务。在任务参数后、目标参数前加 `--images`，需要写入时另加 `--write`。当前 Mac 自动路由不支持附图。required_label 只验证当前模型路径，不会随技能回放继承。不要将模型识别出的聊天名称单独用作发送依据。

持续视觉会话和反复执行固定任务用途不同。需要复用本机窗口执行器时可用 `python3 "$DP" resident PORT MODEL --adaptive --skills "$LIB"`，只在已授权时追加 --write。按[常驻进程协议](https://github.com/jackwangfeng/desktop-pilot/blob/v0.18.0/docs/pilot-agent.md)发送逐行请求。不要自行创建常驻服务。

## 本地记忆

只在需要记忆且已经授权时启用。使用私有目录，按账号和业务隔离。不要保存凭据、邀请、未授权聊天或整屏内容。

```sh
printf '%s\n' '{"op":"status"}' | python3 "$DP" agent --memory "$DB"
printf '%s\n' '{"op":"set","key":"导出格式","text":"CSV"}' | python3 "$DP" agent --memory "$DB"
printf '%s\n' '{"op":"get","key":"导出格式"}' | python3 "$DP" agent --memory "$DB"
```

默认保留期为 30 天，事实也会过期。可用 status 检查当前设置。同键 set 会更正当前值。删除前核对记录 ID。事实不会自动变成操作权限。记录任务摘要时把 --memory DIR 放在任务文件之前。更多操作见[记忆协议](https://github.com/jackwangfeng/desktop-pilot/blob/v0.18.0/docs/task-memory.md)。
