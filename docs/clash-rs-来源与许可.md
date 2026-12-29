# clash-rs 二进制来源与许可（N2，原样塞入，不 fork、不改源码）

| 项 | 值 |
| --- | --- |
| 版本 | `clash-rs 0.14.1`（`clash-rs.exe -v` 原文：`clash-rs 0.14.1`；`/version` 返回 `{"version":"0.14.1","meta":false,"commit":"04a85af"}`） |
| 官方 release 页 | `https://github.com/ibigbug/clash-rs/releases` → 重定向到 `https://github.com/oxi-proxy/clash-rs/releases/tag/v0.14.1` |
| 下载地址 | `https://github.com/oxi-proxy/clash-rs/releases/download/v0.14.1/clash-rs-x86_64-pc-windows-msvc.exe` |
| SHA-256（实测） | `f007680b77b95587429ef2cecbc78d43dcb0008a41f85083b7c649086e1199d1` |
| 官方 SHA256SUMS | `f007680b77b95587429ef2cecbc78d43dcb0008a41f85083b7c649086e1199d1  clash-rs-x86_64-pc-windows-msvc.exe`（与实测一致） |
| LICENSE | `https://github.com/oxi-proxy/clash-rs/releases/download/v0.14.1/LICENSE`，SHA-256 `c71d239df91726fc519c6eb72d318ec65820627232b2f796219e87dcf35d0ab4`（Apache-2.0，随包保留于 `bin/clash-rs/LICENSE`） |
| wintun.dll | 官方 `https://www.wintun.net/builds/wintun-0.14.1.zip` 中 `wintun/bin/amd64/wintun.dll`，SHA-256 `e5da8447dc2c320edc0fc52fa01885c103de8c118481f683643cacc3220dafce`；与可执行文件同目录 |
| 文件名 | 仅将发布包重命名为 `clash-rs.exe`，二进制字节与官方 release 完全一致，未改一行源码 |

落盘位置：`repo/bin/clash-rs/{clash-rs.exe,wintun.dll,LICENSE}`。真机覆盖安装时按既有 cutover 流程复制到 `<root>\bin\clash-rs\`，本施工包不执行覆盖安装（见交付报告的未测试清单）。
