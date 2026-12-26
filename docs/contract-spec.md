# LocalEgress 契约规格（contract-spec）

> 适用版本：4.0（基线 2.2.12 `da15bbd`）。本文件是 `status.json` 快照、命令回执、错误分级与异步归属的唯一字段约定；Rust 核心、服务进程与 GUI 前端都以本文件为准。
> 兼容原则：旧版本写出的快照必须能被新版本解析；新增字段全部带默认值，旧字段的字符串取值不改名。

## 1. 快照文件 `status.json`

服务约每秒重写一次。读者必须容忍缺失文件、半写入文件；除服务自身外，任何模块都不得写该文件。所有字段缺省即零值/空串/`false`。

### 1.1 既有字段（2.2.12 兼容，字段名 camelCase）

| 字段 | 类型 | 含义 |
|---|---|---|
| `time` | string | 快照本地时间戳 |
| `upstream` | bool | 上游 TCP 可达 |
| `adapter` | bool | TUN 适配器存在；热点模式按设计为 `false`，不是故障 |
| `health` | bool | 端到端 TUN 健康探测；热点模式按设计为 `false` |
| `proxyEnable` | number | WinINET `ProxyEnable` |
| `proxyServer` | string | WinINET `ProxyServer` |
| `mihomoPid` | number | 运行中核心 PID，无核心为 0 |
| `preset` | string | 当前预设：`global` / `cn-direct` / `direct` |
| `service` | string | 服务状态词，见 §2.1 |
| `lastError` | string | 最近一次错误详情 |
| `activeUpstream` | string | 当前生效上游 `kind host:port` |
| `conflicts` | string[] | 冲突项列表 |
| `controller` | bool | 回环控制器可达 |
| `hotspotCompat` | bool | 当前是否让出 TUN 给手机监听 |
| `hotspotAdapter` | string | 热点适配器名 |
| `hotspotProxy` | string | 手机监听 `"<ip>:<port>"`，关闭为空 |
| `outboundInterface` | string | 核心绑定网卡；空为自动探测 |
| `leaseId` | string | 当前服务租约标识；无租约为空 |
| `leasePhase` | string | 租约阶段：`ACQUIRING` / `ACTIVE` / `RELEASING` |
| `leaseOwner` | string | 租约持有者，恒为 `LocalEgress service` |
| `recoveryBlocked` | bool | 恢复是否被未知系统状态拒绝 |
| `recoveryBlockedReason` | string | 被拒原因原文，界面不得另造文案 |
| `recoveryRequestedAt` | string | 恢复请求时间戳 |
| `followState` | string | 自动跟随状态词，见 §2.2 |
| `followTarget` | string | 最近跟随目标 `kind host:port`；无则为空 |
| `followMessage` | string | 最近跟随尝试的人读详情；空闲为空 |

### 1.2 4.0 新增：归属标记 `provenance`

```json
"provenance": {
  "generation": 3,
  "attemptToken": "attempt-7",
  "targetId": "upstream",
  "producedAt": "2026-12-27 05:00:00"
}
```

| 字段 | 类型 | 含义 |
|---|---|---|
| `generation` | number | 配置代次；配置重载或服务重启递增 |
| `attemptToken` | string | 本次上游切换/跟随尝试标识；空表示旧版快照 |
| `targetId` | string | 视图、连接或规则目标标识 |
| `producedAt` | string | 快照产生时间，格式同 `time` |

**旧版兼容**：`provenance` 缺省为空标记集（legacy）。旧快照不带本字段时，归属检查放行，界面行为与 2.2.12 一致；只有标记集非空时才做严格匹配。

## 2. 状态词与类型化分类

### 2.1 服务状态 `service`

| 快照词 | 类型化状态 | 分类 |
|---|---|---|
| `running` | `Running` | 活跃（正在承载流量） |
| `starting` | `Starting` | 过渡态 |
| `recovery-required` | `RecoveryRequired` | 需要介入 |
| `blocked` | `Blocked` | 需要介入 |
| `stopped` | `Stopped` | 终态 |
| 其他/空 | `Unknown` | 未知，不得当作健康 |

判定规则（核心 `le-core::state_model::ServiceState`，前端 `derive.ts` 同口径）：

- 活跃：仅 `running`。
- 终态：仅 `stopped`。
- 过渡态：`starting`。
- 需要介入：`recovery-required`、`blocked`。

### 2.2 跟随状态 `followState`

| 快照词 | 类型化状态 | 分类 |
|---|---|---|
| 空 / `idle` | `Idle` | 空闲 |
| `following` | `Following` | 尝试进行中 |
| `followed` | `Followed` | 已完成（成功） |
| `prompt` | `Prompt` | 双端存活，仅提示不切换 |
| `follow-failed` | `Failed` | 已完成（失败） |

进行中：`following`；已落定：`followed`、`follow-failed`。

## 3. 命令回执 `CommandReceipt`

界面提交意图，后端判定状态，界面只渲染回执词，不自行推导业务结论。

| 回执词 | 含义 | 是否落定 |
|---|---|---|
| `pending` | 通道已受理，结果未回 | 否 |
| `accepted` | 后端接受请求，效果尚未回读验证 | 否 |
| `verified` | 已接受且回读校验通过 | 是 |
| `rejected` | 后端拒绝，带错误码 | 是 |
| `unconfirmed` | 超时或通道中断，未取得结论 | 是 |

## 4. 错误分级 `ErrorSeverity`

| 级别 | 含义 | 处置取向 |
|---|---|---|
| `retryable` | 瞬时网络、控制器暂不可达 | 可自动重试 |
| `manual` | 配置冲突、凭据缺失、规则非法 | 需用户处理 |
| `fatal` | 数据损坏、核心无法启动 | 阻断继续 |
| `readonly` | 只读诊断信息 | 不触发处置动作 |

## 5. 异步归属规则

1. 跟随切换、服务重启、快照回写都携带 `generation + attemptToken + targetId`。
2. 一个异步结果要更新当前界面状态，必须三项全部匹配快照归属；任一不符，结果只进日志审计，不覆盖当前状态。
3. 旧版空归属标记（legacy）不拦截结果，保证升级过渡期可用。
4. 迟到结果、旧代次结果、跨目标结果属于同一类：不写当前快照。

## 6. 边界与不变量

- 控制器 secret 在任何快照、回执或诊断 DTO 中都不出现字段（不是空字段，是无字段）。
- 凭据与 secret 不进入核心日志、错误信息与前端 DTO。
- 路由、规则顺序、ACL 语义与配置文件格式在 4.0 不改变。
- 状态分类是纯函数：同一输入必得同一输出，界面不得在视图层另写一套判定。
