# 把 D:\LocalEgress 接到 GitHub（避免多一层子文件夹）

GitHub Desktop 的 **File → New Repository** 默认会在
`C:\Users\Administrator\Documents\GitHub\<仓库名>` 新建一个子文件夹，
这和你现有的项目 `D:\LocalEgress` 不是同一个目录，所以“匹配不上”。

**不要把 `D:\LocalEgress` 移动或改名**：服务注册的路径是
`D:\LocalEgress\bin\app\LocalEgress.Service.exe`，计划任务也指向它；
移动会导致服务/TUN/托盘全部失效，需要重装。

## 方案 A（推荐，不需要任何 URL）

1. GitHub Desktop → **File → Add Local Repository…**
2. 选择 `D:\LocalEgress`（它已经是 git 仓库，分支 `main`）。
3. 如果提示 “not a Git repository”，说明选错了目录；确认选的是 `D:\LocalEgress` 而不是 `bin` 或 `src`。
4. 右上角 **Publish repository**：
   - 取消勾选 “Keep this code private”（如果要开源）；
   - 点 Publish。
   GitHub Desktop 会直接在这个目录上创建远程仓库并设置 `origin`，
   **不会**再建 `Documents\GitHub\...` 子文件夹。

## 方案 B（已经在 GitHub 网页上建了空仓库）

把仓库地址给我，或自己运行：

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File scripts\set-remote.ps1 -Url https://github.com/<你的账号>/<仓库名>.git
```

脚本会：设置/更新 `origin` → fetch → 远端为空则 push；远端有 README 等提交则先 merge 再 push。
推送认证用 GitHub Desktop 登录的凭据；如果命令行提示登录，先在 GitHub Desktop 里登录一次。

## 方案 C（已经误建了 Documents\GitHub\LocalEgress）

如果那个文件夹里只有 GitHub 自动生成的 `.git`/README，可以删掉整个文件夹，改用方案 A。
不要把它和 `D:\LocalEgress` 合并——两边历史无关，合并只会添乱。

## 仓库里不会提交的东西

`.gitignore` 已排除：`bin/`、`data/`、`logs/`、`dist/`、`demo.exe`、
`config/localegress.json`（本机实际配置）、`config/*.bak_*`。

仓库里保留的是 `config/localegress.default.json`（`direct_processes = []`），
使用者按 `docs/quickstart.md` 复制为 `config/localegress.json` 后再填自己的代理进程名。

## 匿名发布提醒

`git config --global user.name/user.email` 目前是 `xiongweilai / 875997378@qq.com`。
如果按 G3 走匿名发布，先在 GitHub Desktop 的仓库设置里改提交身份，或另建一个专用账号，
否则提交记录会带真实信息。
