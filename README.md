# lazymaus

MausBot 可编辑文件浏览器。lazygit 风格的终端界面，在 `/root/.openmausbot` 里只显示需要人工维护的文件。

名字取自 lazygit —— 交互形态一致，对象换成 MausBot 的数据目录。

## 为什么

数据目录约 1.1G、3000+ 个文件，绝大多数是数据库、事件流、缓存和心跳。真正要手改的只有：

| 路径 | 用途 |
|---|---|
| `workspaces/<id>/memory/*` | bot 的长期记忆（分主题 markdown） |
| `workspaces/<id>/tools/*` | bot 自己写的工具脚本 |
| `workspaces/<id>/MEMORY.md` | 常驻记忆，200 行 / 24KB 预算 |
| `bots/<id>/SOUL.md` | 人设，24000 字节硬上限 |
| `team-memory.json` | 团队共享记忆 |
| `bots.json` | bot 定义（名字/头衔/模型） |
| `default-bot.json` | 默认协调 bot |

## 安装

```bash
cd ~/.config/lazymaus
cargo build --release
install -m 755 target/release/lazymaus /usr/local/bin/lazymaus
```

单文件可执行，677KB，无运行时依赖。

## 用法

```bash
lazymaus              # 打开界面
lazymaus --list       # 列出全部可编辑文件（给外部工具用）
lazymaus --path hazel # 打印某个 bot 的 SOUL.md 路径
lazymaus /other/root  # 指定其他数据目录
```

## 界面

```
 lazymaus  1 Bots  2 Team /root/.openmausbot
╭ Bots ────────────────╮╭ Scout · Product Manager ──────────────────────╮╭ 详情 ──────────╮
│ Scout        13      ││▾ memory/  (11)                                ││Scout           │
│  Product Manager     ││  ▸ log/  (6)                                  ││Product Manager │
│ Pixel        11      ││· confluence.md  3.2K                          ││                │
│  System Architect    ││· memory-files.md  1.6K                        ││id  dffaf6c4…   │
│ Nova         11      ││· sessions.md  3.0K                            ││文件 13         │
│  Silicon Design Engin││· team.md  420B                                ││memory 11       │
│ ...                  ││◆ MEMORY.md  3.4K · 40/200 行                   ││MEMORY.md       │
╰──────────────────────╯│★ SOUL.md  545B · 2% / 24K                     ││███░░░░░ 20%    │
                        ╰────────────────────────────────────────────────╯│SOUL.md         │
                                                                          │░░░░░░░░  2%    │
                                                                          ╰────────────────╯
```

左栏选 bot，中栏是文件树，右栏显示该 bot 的记忆预算进度。

## 键位

| 键 | 作用 |
|---|---|
| `j`/`↓` `k`/`↑` | 上下移动 |
| `g` `G` | 跳到首/尾 |
| `⏎` `o` | 打开文件（挂起界面 → `$EDITOR` → 退出编辑器自动回到界面） |
| `tab` `空格` | 展开/折叠目录 |
| `h` `l` | 折叠 / 展开 |
| `J` `K` | 下一个 / 上一个 bot |
| `1` `2` `3` | Bots 页 / Team 页 / 回收站 |
| `d` | 删除到回收站（可撤销） |
| `D` | 永久删除（不走回收站） |
| `u` | 撤销上一次删除 |
| `r` | 重扫磁盘 |
| `?` | 帮助 |
| `q` | 退出 |

界面每 500ms 自己检查磁盘有没有被别处改动，变了就自动刷新，一般不用按 `r`。

## 自动刷新

别的窗口在改文件、服务在写记忆，界面会自己跟上——不用按 `r`。

实现方式是每 500ms 算一次磁盘指纹（只 `stat` 目录项和文件的 mtime/大小，不读内容，实测 3.4ms）。指纹变了才重扫，重扫 10ms 量级。有变化时标题栏亮一个 `●`，两秒后消失。

**光标不会跳。** 重扫前记住当前选中的路径，扫完把光标放回同一个文件上。正在输入删除确认时不刷新，免得光标错位。

**状态栏不会被冲掉。** 只有文件数或 bot 数真的变了才写状态栏；bot 每分钟写日志这类内容变化只亮 `●`，不抢状态栏——否则你刚看到的提示每半分钟就没了。

**折叠状态保持。** 你手动展开过的目录仍然是展开的，只有新出现的 `log/` 这类目录才会被默认折叠。

日常删除按 `d`，文件移到 `<数据目录>/.lazymaus-trash/<时间戳>/`，原相对路径保留，附 `.meta.json` 记录来源。按 `u` 直接撤销最后一次。按 `3` 进回收站页：`⏎` 恢复、`x` 彻底删除单条、`X` 连按两次清空。

`D` 是永久删除，不经过回收站，确认框标红。

**删除前一定确认。** 文件显示大小和路径；目录含 5 个及以上文件时，要求把目录名原样打进去——这些是 bot 的记忆，删了它就失忆，值得多按几个键。

**三个 JSON 受保护。** `bots.json`、`team-memory.json`、`default-bot.json` 是服务运行时状态源，直接删会让服务读到残缺状态。界面里按 `d` 只会提示「请用服务 API 修改」。

**不停服。** 删除是文件系统层的 `rename()`（回收站在数据目录内，同设备），原子、瞬间完成，服务不需要停。

## 设计取舍

**`memory/log/` 默认折叠。** 那是 bot 每天自动写的流水，单个文件能到 77KB。主题文件（`团队管理.md`、`发放台账.md` 这类）才是一眼要看的。折叠目录用 `▸`，展开用 `▾`，没有子项的目录不显示箭头。

**预算实时显示。** `MEMORY.md` 对 200 行 / 24KB，`SOUL.md` 对 24000 字节。超了标红——这两个是服务端会截断的硬限制。

**按 `⏎` 打开、退出编辑器自动回到界面。** 流程是：挂起界面（退出交替屏、关 raw mode）→ 在同一个终端跑 `$EDITOR` → 编辑器退出后重新进交替屏并清屏重绘。`Terminal` 对象只建一次，不重建——重建会让 crossterm 的事件流失效，按键就收不到了。

## 环境变量

- `MAUSBOT_ROOT` — 数据目录，默认 `/root/.openmausbot`
- `EDITOR` — 打开文件用的编辑器，默认 `nvim`
