# clash-rs 0.14.1 / fork 态配置平移对照表（N2 / N3.3 / N3.4 / B 案 F4）

> B 案 fork 态：`core-src` 本地分支 `localegress-fork` 已补 `/configs tun` 自答（F1）、`/traffic` 与 `/logs`（F2）、指纹默认值（F3）与只读治理端点（F4）。下文 §1–§4 为 A 案原样核实测基线，§5 为 fork 态逐条差异。

判定方法（真机非特权可执行的部分，证据见 `D:\LocalEgress-clashrs-test\evidence\`）：
- `clash-rs.exe -t --strict-config -f <yaml>`：严格拒绝未知字段；
- `clash-rs.exe -t -f <yaml>`：默认模式验证完整配置（含代理类型、规则引用）；
- `clash-rs.exe -d <dir> -f <yaml>` 非 TUN 启动 + 环回控制器逐端点 GET 原文；
- 上游 `v0.14.1` 源码 `clash-lib/src/config/def.rs`、`clash-lib/src/app/api/handlers/config.rs`、`COMPATIBILITY.md` 交叉核对。

## 1. 字段总表（直通 / 翻译 / 不支持）

| Local 生成字段 | clash-rs 0.14.1 | 分类 | 处理与证据 |
| --- | --- | --- | --- |
| `mode: rule` | `mode` | 直通 | `--strict-config` 通过 |
| `ipv6: true/false` | `ipv6` | 翻译（附增） | 顶层的 `ipv6` 直通；当 `true` 时翻译层额外写入 `tun.gateway-v6: "fd00:1234::1/64"`，因为 clash-rs 只有显式 `gateway-v6` 才装 IPv6 TUN 网关并纳入全 IPv6 路由（`COMPATIBILITY.md` §TUN routes） |
| `log-level: warning` | `log-level` | 直通 | `--strict-config` 通过 |
| 顶层 `interface-name: "<物理网卡>"` | `interface-name` | 直通 | `def.rs` 中 `pub interface: Option<String>`，`#[serde(alias = "interface-name")]` |
| `external-controller: 127.0.0.1:<port>` | 同键 | 直通 | 环回控制器实测 200 |
| `secret: "<32 hex>"` | 同键 | 直通 | Bearer 认证实测 200 |
| `find-process-mode: strict` | 无 | **不支持** | `--strict-config` 报 `unknown field(s) in config: find-process-mode`。翻译层移除并写 `clash-rs translate warning: unsupported field find-process-mode`；`PROCESS-NAME` 规则仍留在文件中，但运行时进程归属未验证 |
| `dns.enable / ipv6 / enhanced-mode / fake-ip-range` | 同键 | 直通 | `--strict-config` 通过 |
| `dns.use-hosts / respect-rules` | 同键 | 直通 | `--strict-config` 通过 |
| `dns.fake-ip-filter` | 同键 | 直通 | 智能体兼容域名 + 用户过滤域名原样进入 |
| `dns.fake-ip-filter-mode: blacklist` | 无 | **不支持** | `--strict-config` 报 `unknown field(s) in config: dns.fake-ip-filter-mode`。翻译层移除并警告；clash-rs 的 `fake-ip-filter` 按黑名单语义工作 |
| `dns.nameserver` | 同键 | 直通 | 默认 `223.5.5.5` / `119.29.29.29` |
| `dns.nameserver-policy`（`https://1.1.1.1/dns-query#PROXY`） | 同键 | 直通 | `--strict-config` 通过；`#PROXY` 绑定语义待真机 DNS 实测 |
| `tun.enable / stack / mtu` | 同键 | 直通（语义差异） | `stack: gvisor` 被接受，但 `COMPATIBILITY.md` §TUN stack 明确：四种 stack 名都走 clash-rs 原生 smoltcp 栈，不是 mihomo 的 gVisor；翻译层告警标注 |
| `tun.dns-hijack / auto-route / auto-detect-interface / strict-route / route-exclude-address` | 同键 | 直通 | `--strict-config` 通过 |
| `tun.interface-name: "Meta"` | 无此键，对应 `tun.device-id` | **翻译** | `--strict-config` 报 `unknown field(s) in config: tun.?.interface-name`。`def.rs` 有 `device_id`（别名 `device`、`device-url`，默认 `utun1989`）。翻译层写 `tun.device-id: "Meta"`，保留网卡名，告警注明 |
| `proxies[].type: socks5`（含 `udp`） | 同键 | 直通 | `--strict-config` 通过 |
| `proxies[].type: http` | 无 | **不支持** | `-t` 报 `proxy 'Upstream-2' has unknown type 'http': expected one of direct, reject, ss, socks5, anytls, trojan, vmess, vless, wireguard, tor, tuic, naive, hysteria2, ssh, shadowquic, tailscale ...`。翻译层移除该代理及其 `proxy-groups` 引用并逐条告警，不静默丢弃 |
| `proxy-groups`（select / fallback） | 同键 | 直通 | fallback 组（含 `url`/`interval`）`--strict-config` 通过 |
| `rules`：`PROCESS-NAME` / `IP-CIDR,...,no-resolve` / `AND,((NETWORK,UDP),(DST-PORT,443)),REJECT` / `DOMAIN-SUFFIX` / `GEOSITE,cn` / `GEOIP,CN` / `MATCH` | 同语法 | 直通（解析层） | `clash-rs -t` 与 `--strict-config` 均接受；运行时的 GEOSITE/GEOIP 数据库与 `PROCESS-NAME` 进程归属属于真机未测项 |

翻译层实现：`crates/le-core/src/clashrs.rs`；翻译输出严格模式实测：`evidence/01-clashrs-strict-config-ok.txt`（`configuration file ... test is successful`，`STRICT_EXIT=0`）。

## 2. 四个平移关注点

| 关注点 | 平移结果 | 真机判定 |
| --- | --- | --- |
| 智能体兼容域名 | 内置 17 个 `+.domain` + 用户自定义域名，同时进入 `dns.fake-ip-filter` 与 `dns.nameserver-policy`（`#PROXY` 的 DoH）；翻译层原样保留，见 `evidence/probe/translated-default.yaml` | 未测（需真机 DNS 解析与 SSRF 对照） |
| fake-ip | `enhanced-mode: fake-ip`、`fake-ip-range: 198.18.0.1/16`、`fake-ip-filter` 直通；`fake-ip-filter-mode: blacklist` 移除并告警（clash-rs 内建黑名单语义） | 未测 |
| 规则分流 | L1 私网/节点 DIRECT → L2 QUIC REJECT → 用户规则 → L3 Google 域名钉 PROXY / `GEOSITE,cn` / `GEOIP,CN` / `MATCH`，语法全部被 `clash-rs -t` 接受 | 未测（需同配置双核规则命中与出口对照） |
| 进程规则 | `PROCESS-NAME` 语法直通；但 `find-process-mode: strict` 无对应项，clash-rs 的进程查找机制未验证 | 未测，且已明确告警 |

## 3. 控制器自答语义逐项实测（N3.3 的非 TUN 部分）

启动命令：`clash-rs.exe -d <core dir> -f evidence/probe/clashrs-min.yaml`（tun 未启用，无需管理员），Bearer `probe-secret-0123456789abcdef`。原文存于 `evidence/controller-probe/`。

| Local 现用端点 | clash-rs 0.14.1 | 判读 |
| --- | --- | --- |
| `GET /configs` | 200：`{"bind-address":"0.0.0.0","mode":"rule","log-level":"info","ipv6":false,"unified-delay":false,"allow-lan":false,"listeners":[],"dns-listen":{}}` | **语义缺失**：无 `tun` 对象、无 `tun.enable`、无 `interface-name`。上游 `config.rs` 的 `GetConfigResponse` 结构体本身不含 `tun` 字段，`PATCH /configs` 的 `PatchConfigRequest` 也不含 `tun`；Local 的 `verify`（TUN 健康主证人）与热点模式 `PATCH tun.enable=false` 均无对端语义，适配层不能在不伪造兼容的前提下补齐 |
| `GET /connections` | 200：`{"downloadTotal":0,"uploadTotal":0,"connections":[],"memory":5390336,"recentFailures":[],"recentClosed":[]}` | 语义基本一致（多出 `memory`/`recentFailures`），需真机连接流对照 |
| `GET /proxies` | 200：含 `Upstream`、`GLOBAL`、`REJECT`、`PROXY` | 语义基本一致；`/proxies/PROXY` 返回 `{"now":"Upstream",...,"type":"Selector",...}` |
| `GET /traffic` | **404** | 缺失端点 |
| `GET /logs` | **404** | 缺失端点 |
| `GET /version` | 200：`{"version":"0.14.1","meta":false,"commit":"04a85af"}` | `meta` 为 `false`（mihomo 为 `true`），属于指纹差异 |

## 4. 指纹盘点（N5，静态部分；真机截图未测）

| 指纹维度 | mihomo（默认核心） | clash-rs 0.14.1（原样） | 可否靠配置改 |
| --- | --- | --- | --- |
| 进程名 | `mihomo.exe` | `clash-rs.exe`（本次仅重命名） | 可（改名），但进程内特征未测 |
| 网卡名 | `Meta`（`tun.interface-name`） | `Meta`（翻译为 `tun.device-id`；缺省为 `utun1989`） | 可（`device-id`） |
| 假地址段 | `198.18.0.1/16` | `198.18.0.1/16`（`dns.fake-ip-range`）；TUN IPv4 网关随 `tun.stack` 取 `198.18.0.1/30` | 部分可（DNS 段可，TUN 网关由核心推导） |
| 日志上游字样 | `mihomo: …`（`data/logs/mihomo.log`） | 同一日志文件，但核心自身输出措辞来自 Rust 实现 | 部分可（文件名可，内容措辞需 fork） |
| 控制器特征 | `/configs` 含 `tun.enable`；`/traffic`、`/logs` 可用；`/version meta=true` | `/configs` 无 `tun`；`/traffic`、`/logs` 404；`/version meta=false` | **改不掉，必须 fork** |
| 路由表 / WFP 规则 | mihomo auto-route + strict-route | clash-rs `auto-route` + Windows WFP（严格路由时） | 真机未测 |

本包不提前改指纹充进度；上表作为 B 案 fork 改动清单的输入。

## 5. fork 态差异逐条解释（F4）

| 项 | A 案原样（v0.14.1 / 04a85af） | B 案 fork 态（localegress-fork） | 差异来源与判读 |
| --- | --- | --- | --- |
| `dns.fake-ip-range` | `198.18.0.1/16` | `100.99.0.1/16`（翻译层改写 + 核心默认同步改） | F3：离开 `198.18.0.0/15` 指纹段；**P7 扩展批**：`le_core::audit::FakeIpPool` 按当前核心配置假段判定，mihomo 判 `198.18.0.0/15`、fork 判 `100.99.0.0/16` + `fd99:1234::/64`，各判各段；`100.99.0.0/16` 属 `100.64.0.0/10` CGNAT，绝不写入通用 `is_fake_ip` |
| `dns.fake-ip-range6` | 默认空 | `fd99:1234::1/64`（翻译层补写 + 核心默认同步改） | F3：v6 假地址段一并换；与 `tun.gateway-v6` 同段 |
| `tun.gateway-v6`（`ipv6: true`） | 翻译层写 `fd00:1234::1/64` | `fd99:1234::1/64`，与 v6 假地址池对齐 | F3/F4 |
| `tun.device-id` | 翻译层 `device-id: "Meta"`；核心缺省 `utun1989` | `LocalEgress-TUN`（翻译层与核心默认一致） | F3：不带 clash/mihomo/Meta 字样，与 Local 命名一致；真机网卡列表待核 |
| 进程名 | `clash-rs.exe` | `LocalEgress-Engine.exe`（`le_core::FORK_CORE_EXE`） | F3：不带上游字样；真机进程列表待核 |
| `GET /configs` | 无 `tun` 对象 | `tun: {"enable":bool,"interface-name":...,"device-id":...,"ipv6":...,"interface-visible":...}` + 顶层 `interface-name` | F1：来自 `oxi-tun` 真实生命周期任务与系统网卡表，非配置请求值；TUN 回滚时 `enable=false` |
| `PATCH /configs` 带 `tun` | 静默忽略（字段不存在） | `400 Bad Request` 明确报错 | F1：禁止静默吞；热点兼容场景若走此 PATCH 将显式失败，登记为已知限制 |
| `GET /traffic` | 404（仅 `/ws/traffic`） | `{"up":u64,"down":u64}`；WS Upgrade 转交 `/ws/traffic` | F2：与速率卡同一 `StatisticsManager::now()` 采样 |
| `GET /logs` | 404（仅 `/ws/logs`） | `LogEvent` JSON 数组（`?level=&limit=`，2000 条环形缓冲）；WS Upgrade 转交 `/ws/logs` | F2：无 mihomo 时间戳字段，登记为未补字段，不伪造 |
| `GET /version` | `{"version":"0.14.1","meta":false,"commit":"04a85af"}` | `{"version":"0.14.1","commit":"04a85af"}` | F3：保留版本号与 commit 可追溯，去 `meta` 品牌标记 |
| `GET /` | `{"hello":"clash-rs"}` | `{"hello":"LocalEgress-Engine"}` | F3 |
| `GET /localegress/governance` | 无 | 只读：`core`、`version`、`commit`、`tun`、`ipv6-takeover`、`dns-resolver-ipv6`、`enhanced-mode`、`fake-ip-filter-count` | F4：仅服务层采集，`status.json` audit 块仍是唯一真相，GUI 不直连 |
| `find-process-mode` | 翻译层移除并告警 | 不变（补不了，告警保留） | F4：上游无进程查找后端，接受即假报 |
| `dns.fake-ip-filter-mode` | 翻译层移除并告警 | 不变（补不了，告警保留） | F4：上游内建黑名单语义 |
| `proxies[].type: http` | 翻译层移除代理与组引用并告警 | 不变（补不了，告警保留） | F4：上游无 HTTP 出站，新增属追功能（铁律 7） |

## 6. P7 核心感知扩展批（整改小包-B案P7）

拍板：P7 核心感知扩展批，`PATCH tun` 维持 400；`is_fake_ip` 按当前核心配置假段判定，双核各判各段，禁止把 `100.99.0.0/16` 写死通用判定（CGNAT 误判）。

| 层 | 改动 |
| --- | --- |
| `le-core/src/audit.rs` | 新增 `FakeIpPool`（按 `addr/len` 归一化，支持 IPv4/IPv6）、`fake_ip_pool(core, dns.fake_ip_range)`、`fake_ip_pool_from_core_yaml(core, yaml)`、`p7_verdict_for` / `fake_ip_verdict_in`。`is_fake_ip` 保留为 mihomo 默认 `198.18.0.0/15` 的便捷入口，不含 fork 段 |
| `le-core/src/clashrs.rs` | `FORK_FAKE_IP_RANGE` / `FORK_FAKE_IP_RANGE6` / `FORK_TUN_GATEWAY_V6` 收敛为单一常量来源，翻译层与判定层共用 |
| `le-service/src/audit_runner.rs` | `core_fake_ip_pool` 从 `AppPaths::discover().generated_config_for(settings.core)` 读 `dns.fake-ip-range(6)`，无可用段才回退核心默认；P7 证据行新增 `core=`、`pool=`，v6 回答也纳入判定 |

判定表（同地址、双核各判各段）：

| 地址 | mihomo 池 `198.18.0.0/15` | fork 池 `100.99.0.0/16, fd99:1234::/64` |
| --- | --- | --- |
| `198.18.0.7` | leak | pass |
| `100.99.0.2` | pass（CGNAT，不误判） | leak |
| `fd99:1234::4` | pass | leak |
| `160.79.104.10` | pass | pass |

真机样测原文见 `evidence/fork/p7-dns-sample.txt`（`dns.listen 127.0.0.1:1053`，UDP DNS 原始报文十六进制 + 解码 A/AAAA），复核演算见 `p7-verdict-crosscheck.txt`；PATCH 400 原文见 `p7-patch-tun-400.txt`。样测与 F5 同批验：**本批只采集样测原文，F5 真机六步与七探针整批未跑**，详见 `交付报告-P7整改.md`。

## 7. verify 网卡名按当前核心期望判定

`verify_core_ready` 不再用单一网卡名检查隧道，而是由 `expected_tun_adapter_name(settings)` 按当前核心（`settings.core`，切换时取目标配置、回滚时取恢复配置）给出：

| 当前核心 | 期望网卡名 | 依据 |
| --- | --- | --- |
| `mihomo` | `tun.adapter_name.trim()`，出厂默认 `Meta` | 渲染进 mihomo YAML 的 `tun.interface-name` |
| `clash-rs` | `LocalEgress-TUN`（`clashrs::FORK_TUN_DEVICE_ID`） | 翻译层固定写入 `tun.device-id`，fork 不创建 `Meta` |

`verify` 证据行在 `result=` 后固定带 `core=` 与 `name=`，样测原文见 `evidence/fork/verify-adapter-name-sample.txt`。

## 8. G2 fork 隧道带 v6（p2 治理）

真机现状：fork 接管治 p5，p2 仍 leak（本地 /64 回显），隧道未带 v6。翻译层现在无条件为 fork 生成：

| 键 | 值 | 依据 |
| --- | --- | --- |
| `tun.gateway-v6` | `fd99:1234::1/64`（`FORK_TUN_GATEWAY_V6`），**仅 `ipv6: true`** | fork 的 `TunConfig.gateway_v6`：设置即启用 TUN IPv6；`oxi-tun::all_traffic_routes(gateway_v6.is_some())` 安装 v6 两半默认路由。v5.1 B4：顶层 `ipv6: false` 时**不再写**这一行 |
| `tun.route-address` | `[0.0.0.0/0, "::/0"]`（`ipv6: true`）／`[0.0.0.0/0]`（`ipv6: false`，`FORK_ROUTE_ADDRESS_V4`） | `::/0` 使 IPv6 进入 TUN；IPv4 默认必须并列，否则 `routes()` 会关掉 `route_all` 只剩 v6 路由、IPv4 接管反而丢失。v5.1 B4：`ipv6: false` 时带 `::/0` 会把 AAAA 全部吞进隧道，而本机若无可用 IPv6，核心对 `[2409:…]:443` 出站必然 `os error 10022`（11 分钟 1488 条），国内双栈站点全部 8 秒超时 |
| `dns.fake-ip-range6` | `fd99:1234::1/64`，**仅 `ipv6: true`** | 与 G1 读到的 fork 假段一致（v4 在前 v6 在后的稳定标签 `100.99.0.0/16,fd99:1234::/64`）。`ipv6: false` 时不写，`GEOIP/GEOSITE` 之外 p7 读到的池就只有 `100.99.0.0/16` |

`check()` 的 `0.0.0.0` 毒路由不变量仅对 `route-address:` 这一行豁免：该键是 fork 的声明式 TUN 路由集，不是系统 `route add` 条目；其余行仍严格禁止 `0.0.0.0`。`p2` 探针代码一行未改（`ipv6_verdict` 保持原口径），切回 mihomo 后 p2 仍是已知 leak，不靠改探针凑绿。上游/系统不支持 v6 时 p2 的 echo 源不可达 → `untested` + `no-echo-source`，不假 pass。

风险登记：v6 全栈可能影响局域网/Tailscale 路由；冲突如实报并回滚（回滚到 `ip.ipv6=false` 的配置或切回 mihomo 核）。真机 p2 判定与两态 compat 复核需管理员会话，本批只给配置、严格校验与 DNS 样测原文。
