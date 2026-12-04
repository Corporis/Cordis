# Tether 打磨目标

2026-12-04 调研。对照对象：iPhone 上的 Termius、Blink、Prompt 3、Secure ShellFish、
La Terminal、WebSSH、Moshi、Echo、Pocketty；桌面上的 Ghostty、iTerm2、Warp、WezTerm、
Kitty、Windows Terminal、Tabby、Wave、Termius、Royal TSX、VS Code Remote-SSH；连接与安全上的
mosh、Eternal Terminal、Tailscale SSH、Teleport、Cloudflare Access、step-ca，以及
LUMI / CSC / NAISS / PDC / NSC 等 HPC 中心的登录要求。每一项都对照过本仓库代码；
标 **（待核实）** 的是没在代码里确认的。

## 不变的约束

下面每个目标都先过这几条（`CLAUDE.md`、`.claude/notes/law.md`）：

- **窗口是安静的外框**：图标加悬停名，没有句子；提示框只有标题和动词。
- **只组合，不重写**：能力先找上游（libghostty-vt、russh），不自己实现引擎。
- **只有一条对话框路径**（`platform::ask`），每个页面只存在一次。
- **1.0 前不做无障碍**，**iPad 暂缓**，只做 iPhone。
- **SDK 不认识它的使用者**；逻辑放在 core，由 CI 测试。

## 已有的、别人没有的

这些不用再做。描述 Tether 的时候，就是这几点：

- 主机库走 iCloud 同步，不需要账号；密钥、密码、OTP 种子留在各设备的钥匙串里，记录随库同步。
  市面上 Termius 要账号和订阅，Panic Sync 常被抱怨同步失败。
- Cloudflare Tunnel 在 iPhone 上原生可用，不需要 cloudflared，也不需要 WARP。
  调研里没找到第二个 iOS 客户端能做到。
- Handoff：Mac 的终端交给手机，不经中继、不需要 VPN，也不用配对（ADR 0033）。
- 可以从密码管理器导入（Credential Exchange），也读取 `~/.ssh/config`。
- 粘贴图片或文件时，先上传到远端，再把路径打进命令行。Termius 和 ShellFish 有同样的功能，被当作卖点。
- 远程文件编辑：保存会写回，遇到冲突让人选择。
- Mac 上靠 OpenSSH 的 ControlMaster，一台主机只登录一次。
- iPhone 在后台用静音播放保活。
- 多行粘贴前先确认。
- 链接、路径可以 ⌘ 点击打开。
- 支持 Kitty 图形。
- 插件可以做 Live Activity。
- 渲染用 libghostty-vt 加 wgpu。Termius 8 和 Pocketty 也换到了 libghostty，方向一致。

---

## P0 每天都会碰到的摩擦（改动小，价值高）

### 1. 连接失败时说清原因，带上服务器的原话

- **现状**：LUMI 关站维护时，服务器先发了 "Access to the system has been closed for security
  reasons…"，另一台节点回了 "Exceeded MaxStartups"。Tether 把这些都丢了，只显示
  "Channel send error"（`5838fc4` 已改成"连接已断开"），用户只能一直点重试。
- **市面**：Termius 7.3.5 起会显示登录时的 banner；ShellFish 的 mosh 报错写明原因和修法。
  调研中没有哪个客户端把失败原因分类清楚，这是空白。
- **目标**：
  - 按原因分成几类：DNS 解析失败、连接被拒、超时、握手前就被关闭、认证被拒、主机密钥变化。
  - 认证被拒时列出服务器仍接受的方式。
  - 握手前被关闭（MaxStartups 或 OpenSSH 9.8 的 PerSourcePenalties）时，提示是等待而不是重试。
  - 服务器的 banner 和断开原因是"数据，不是文案"，作为对话框的那一行附加说明显示。
- **涉及**：`crates/tether-ssh`（russh `Handler::auth_banner` 和断开原因）、`SshError`、
  桌面端的登录对话框。

### 2. 手机输入框复制要两次长按

- **现状**：长按不会选中文字；点 Select All 后菜单会关掉。要复制得：长按 → Select All → 再长按 → Copy。
- **市面**：iOS 原生和 Termius 都是长按选词并带拖拽把手，ShellFish 双击选词、三击选行。
- **目标**：
  - 长按选中手指下的词，菜单同时给出 Cut / Copy / Paste。
  - Select All 之后菜单留着，换成 Cut / Copy。
- **涉及**：`crates/tether-ui-gpui/src/field.rs`。

### 3. 主机密钥变化后可以当场决定

- **现状**：连接被拒，文案是 "Forget the old key in Settings to trust the new one."
  （`desktop/core/src/known_hosts.rs`），人得自己去设置里找。
- **市面**：VS Code 只弹一个窗；Prompt 3 还修过"密钥变化提示在 iOS 上不出现"的 bug。
  没有哪家做得好，这是机会。
- **目标**：
  - 对话框里写明是哪台主机、经过哪一跳，并列出新旧两个 SHA256 指纹。
  - 按钮是 Replace / Cancel。
  - 首次连接时可以把 HPC 中心公布的指纹粘进来比对（Arrhenius 就公布了）。

### 4. 本轮修复在真机上验证

左滑按钮点不动、长按菜单这两处修复目前只有测试覆盖，要装到 iPhone 上试一遍。
同时用截图确认这几处：Jump Host 和 Tunnel 两种 New Host 布局、深色模式、Mac 设置页的分段控件。

---

## P1 终端基础功能（各家默认都有，Tether 缺）

### 5. 回滚区搜索（⌘F）

- **现状**：命令表里没有 Find。
- **市面**：Ghostty 晚到 1.3 才加上，曾被大量吐槽；1.4 加了循环查找和记住上次查询。
- **目标**：
  - 高亮所有匹配，可以上一个 / 下一个，查到头会回绕，记住上次查询。
  - 先看 libghostty-vt 有没有搜索 API，有就用（只组合，不重写）。
  - 搜索框是图标外框，不放文字。

### 6. 提示符标记（OSC 133）

- **现状**：`tether-terminal` 只读 OSC 7 和 1337 CurrentDir。
- **市面**：
  - iTerm2：跳到上一个 / 下一个提示符，选中整段输出，失败的命令标红并能看到退出码。
  - Windows Terminal：标记显示在滚动条上。
  - Ghostty 1.3：在提示符里点击可以移动光标。
- **目标**：
  - 从 libghostty-vt 拿到语义提示区，经 `tether-terminal` 公开出来（不泄露它的类型）。
  - 桌面端：⌘↑ / ⌘↓ 在提示符间跳转，"选中上一条输出"。
  - 远端没有 shell 集成时，什么也不做。
- 第 7、8 项依赖这一项。

### 7. 命令完成或程序需要关注时通知

- **现状**：Mac 的通知只对插件开放（`platform/mac_notifications.rs`）。
- **市面**：
  - Blink 把 BEL、OSC 9、OSC 777 转成系统通知。
  - ShellFish 和 Termius 支持 OSC 7501 的成功 / 失败状态。
  - Ghostty 1.3 可以按"窗口不在前台、命令超过多久"发通知。
  - Pocketty 和 Moshi 做了端到端加密的推送。
  - 在手机上，"AI 代理需要输入时提醒我"是现在最热的需求。
- **目标**：
  - 不在前台的标签页收到 BEL、OSC 9 或 777，或者长命令结束时，发系统通知，标签页上显示小点。
  - iPhone 在后台保活期间也发本地通知。
  - 点通知回到那个终端。

### 8. 进度条（OSC 9;4）

Ghostty 1.2 和 iTerm2 3.6.7 都已支持：在标签页和 Dock 图标上显示进度，Windows 显示在任务栏。

### 9. 手机终端的触控

- **现状**：终端长按会弹出宿主的菜单（`tether-view/src/view/pointer.rs`）；没有双指缩放。
- **市面**：
  - 双指缩放字号：Termius、Blink、Echo。
  - 按住空格键拖动来发方向键，有三档速度：Termius、ShellFish。
  - 双击选词、三击选行，带拖拽把手：ShellFish、Termius。
  - 三指点按粘贴：Termius。
- **目标**：
  - 双指缩放（和桌面端的缩放走同一个命令）。
  - 按住空格键拖动发方向键。
  - 双击 / 三击选中，带把手。
  - 程序在追踪鼠标时，触控默认发给程序，长按再切回选中。

### 10. 键盘上方的按键栏

- **现状**：按键是固定的：Esc、Ctrl、Option、Tab、四个方向键、键盘开关（`tether-ui/src/phone.rs` 的 `BarKey`）。
- **市面**：
  - Shift+Tab 是 Claude Code 等工具必需的键，Termius 专门为它加了映射。
  - 常用符号 `| ~ / -`，Echo 和 ShellFish 都有。
  - 按住 Ctrl 连按，Blink 支持。
  - 可以自定义，Termius、ShellFish、WebSSH 都能改。
  - 接上实体键盘时整条栏要真正隐藏；Shelly 因为收起后仍占空间被差评。
- **目标**：
  - 加上 Shift+Tab 和一组可横向滑动的符号键。
  - 按键可在设置里重新排序。
  - 接上实体键盘时整条栏让出空间。

---

## P2 连接的韧性

### 11. 断线自动重连，并接回 tmux

- **现状**：有 Reconnect 命令和 tmux 插件，但网络切换或回到前台时不会自动重连（**待核实**）。
- **市面**：
  - 断线后重连并接回 tmux 是 iPhone 端被抱怨最多的痛点。
  - Echo 按 1、2、4… 秒退避重试，上限 15 秒。
  - ShellFish 回到前台会重新接上 tmux。
  - Wave 0.14 用"持久会话"，状态显示在一个盾牌图标上。
- **目标**：
  - 网络变化（NWPathMonitor）或回到前台时，退避重连，再 `attach` 回同一个 tmux 会话。
  - 重连要固定在原先解析到的那个登录节点。像 `lumi.csc.fi` 这种轮询域名，换个节点就找不到那个 tmux 会话了。
  - 状态用图标显示（活着 / 重连中 / 断开），不写文字。
  - 遵守 tmux 插件的铁律：看不到提示符就什么都不输入。

### 12. 一台主机可以有多个备选地址或登录节点

- **市面**：ShellFish 的地址栏可以填逗号分隔的多个地址，按顺序尝试（先局域网，再外网）；WebSSH 有备用地址。
- **HPC 的例子**：Arrhenius 有 login、arrhenius1、arrhenius3；LUMI 有 uan01 到 uan04。
- **目标**：
  - 第一个地址失败（包括 MaxStartups 和维护）时，试下一个。
  - 标签页悬停时显示这次连上的是哪个节点。

### 13. iPhone 上一台主机只登录一次

- **现状**：Mac 有 ControlMaster；iPhone 上走 russh，没有 OpenSSH（**待核实**：
  同一主机的多个标签页、文件浏览器、端口转发是否已经共用同一个连接）。
- **市面**：
  - HPC 中心都建议用 `ControlPersist 2h` 来避免反复输 OTP。
  - VS Code 因为开了多个连接，引发过"2FA 风暴"。
- **目标**：
  - 标签页、文件浏览器、端口转发、tmux 共用一个已经认证过的连接。
  - 最后一个标签页关掉后，这个连接再保留一段时间。

### 14. Tailscale 兼容

- 接受不需要认证的服务器（Tailscale SSH）。
- Tailscale 的检查模式会发一个登录链接，让它能点开。Termius 被报告过显示不出这个链接。
- 让手机在不同局域网时，也能通过 MagicDNS 名字连到 Mac 的 Handoff 服务。

### 15. Handoff 走隧道（需要先写 ADR）

手机不在 Mac 所在的网络时，Handoff 带上隧道路线（端口 2223），自动填好。
这和第 14 项是同一个问题的两种解法，写 ADR 时一起比较。

---

## P3 密钥与安全

### 16. 设备绑定的密钥（Secure Enclave，FIDO2）

- **市面**：
  - Termius 的 SSH ID（2026 年 5 月）：密钥不可导出，只同步公钥，支持 YubiKey。
  - Blink：Secure Enclave，以及经 NFC 用 YubiKey。
  - Prompt 3、La Terminal、Pocketty 也有。
- **冲突**：Tether 现在的模型是"密钥随库同步，各设备平等"。设备绑定的密钥只能作为另一种选择，
  而且要写 ADR，说明它和"放手一处就是放手所有设备"怎么共存。

### 17. SSH 证书

- **背景**：CSC Roihu 用 MyCSC 签发的限时证书；EuroHPC 用户走 EFP SSH CA；Cloudflare 和 step-ca 也都签发证书。
- **目标**：
  - 支持用户证书，在主机页显示到期时间，快到期时提醒。
  - 支持用 `@cert-authority` 信任主机。
- 先确认 russh 对证书的支持程度（**待核实**）。

### 18. Mac 上使用别家的 SSH agent

- **背景**：1Password、Bitwarden、Secretive 都有自己的 agent。1Password 和 Bitwarden 会把所有密钥挨个试一遍，
  结果撞上服务器的 MaxAuthTries。
- **目标**：每台主机能指定用 agent 里的哪把钥匙。
- ADR 0028 规定 Mac 上先走 OpenSSH 登录，agent 可能已经能用（**待核实**）。

### 19. 输入密码时启用安全键盘输入

Ghostty 的 `macos-auto-secure-input` 在本地看到密码提示时自动开启，但在 SSH 里不起作用；
Tether 能识别登录提示，正好补上这一块。开启期间显示一个图标。

### 20. 被拒时显示本机公网 IP

PDC 的密钥限定来源 IP，NSC 也一样，PerSourcePenalties 按来源 IP 惩罚。
连接因此被拒时，在对话框里显示本机的公网 IP。

---

## P4 iPhone 系统集成

### 21. 更容易地添加主机

- 地址栏能识别直接粘贴进来的 `ssh user@host -p 2222` 和 `user@host:port`，自动拆到各个字段。Echo 和 ShellFish 都这么做。
- 支持 `ssh://` 链接：现在只注册了 `tether://`。

### 22. 快捷指令（App Intents）

Connect to Host、Run Command、Upload / Download。ShellFish 和 WebSSH 都有。

### 23. 从 shell 驱动的 Live Activity 和小组件

- ShellFish 的 `widget` 命令，连 cron 都能调用。
- Termius 用 Live Activity 显示当前的连接和端口转发。
- Tether 已经有插件的 Live Activity 通道，扩展到"会话状态"和"长任务完成"即可。

### 24. 在"文件"App 里出现（File Provider）

- Blink 和 ShellFish 都有，带离线缓存和原子上传。
- 工作量大，排在最后；而且 `tether-files` 已经保证传输要么完整落地、要么没有。

---

## P5 桌面端细节

25. **快速终端**：失去焦点自动隐藏、钉住开关、位置和屏幕选项（Ghostty、iTerm2）。先核对现有设置。
26. **键盘选取**：给屏幕上的链接、路径、哈希、IP 标上字母，按字母复制或打开（WezTerm Quick Select、Kitty hints）。
    打开 `file:42` 时跳到那一行。
27. **端口自动发现**：端口插件已经在扫描；新出现监听端口时，在插件图标上加角标，点开可以用浏览器打开。
    VS Code 是弹窗提示，Tether 只能用角标，不能弹出文字。
28. **广播输入**：把一个窗格的输入同时发给选中的多个窗格。Windows Terminal 和 Termius 都有。优先级低。
29. **会话恢复**：重新启动后恢复布局、每个标签页的主机，并自动重连（iTerm2、Wave）。
    `session_history` 已经有一部分，核对还缺什么。

---

## 进度（2026-12-04）

已提交并推送到 dev：84396d6、522e963、32c5577、7ccbf63，以及这次的 ADR 0037。

已做：

- **1** 被拒绝时显示服务器原话：握手前的公告（MaxStartups、维护通知）和断开时的告别语都会进对话框。
- **2** 字段长按菜单加了「选择」，选中后菜单不收起，可以接着复制。
- **3** 主机密钥变了：弹出「旧指纹 / 新指纹」和「替换」；首次信任时可以粘贴官方公布的指纹，对不上就拒绝。
- **4** 新版本装到了 iPhone；模拟器截了 Jump Host、Tunnel 和深色模式。Mac 设置页还没看（要你同意才做实机测试）。
- **5** 滚动历史搜索：⌘F 把主机栏变成搜索框（图标 + 计数 + ↑↓ + 关闭），⌘G / ⇧⌘G，所有匹配高亮，当前匹配加深。用的是 libghostty-vt 自带的搜索。手机上在 ⋯ 菜单里选 Find，导航栏就变成同一个搜索栏；返回主机列表时搜索结束。有点击测试。
- **6** OSC 133：⌘↑ / ⌘↓ 在提示符间跳，⇧⌘A 复制上一条命令的输出。远端没有 shell 集成时什么也不做。
- **7** 通知：
  - BEL、OSC 9、OSC 777 在终端没人看时会给标签页加圆点，并发系统通知，点通知回到那个终端。
  - Mac 和 iPhone 都发（`platform/notifications.rs`）。
  - 一条命令跑了 10 秒以上，在没人看的时候结束，会通知「Done in 3m 05s」。判断依据是 OSC 133 的提示符行：光标回到提示符，就算命令结束。
- **8** OSC 9;4 进度：
  - 标签页底部画一条进度线，失败是红色，暂停是琥珀色。
  - Dock 图标的角标显示所有终端里最慢的百分比；有失败的就显示「!」。
- **9** 触控和字号：
  - ⌘= / ⌘- / ⌘0 调字号（View 菜单），范围 10–24 pt。Mac 触控板捏合也能调。
  - iPhone 上双指捏合调字号：在 GPUI 的视图上挂了 UIKit 的 `UIPinchGestureRecognizer`（`platform/ios_pinch.rs`），只在终端页生效，和 ⌘= / ⌘- 走同一个命令。
  - 按键栏的方向键可以按住拖动：每拖 14 pt 发一次方向键；没拖动就是普通的一下。
  - 程序接管鼠标时，长按仍然弹出菜单，可以从菜单里「选择文字」。
  - 选择手柄：手机上有选区时，渲染器在选区两端画出竖条和圆点（上端在第一格上方，下端在最后一格下方）。手指从圆点开始拖动，就移动那一端，另一端不动；从别处拖动仍是滚动。手柄画在终端自己的渲染层里，所以不受子渲染面遮挡。渲染位置和命中判断用的是同一个函数（`tether_render::handle_knobs`）。有单元测试，模拟器里没有用手指实际拖过。
- **10** 按键栏：
  - 加了 ⇧Tab 和 `| ~ / -`。放不下时这一排横向滚动，键盘键固定在最右边。
  - 接了外接键盘、又没弹出软键盘时，按键栏收起来，终端一直铺到底部。
  - 设置 ▸ 快捷键 ▸ Key Bar 可以上下移动每个键，顺序存在 `window.json` 的 `keyBar` 里。
- **11** 断线和节点：
  - App 不在前台时断线，不再弹窗；回到前台自动重连，tmux 照旧接回去。
  - 重连时先试上次连上的那个地址（见 12），主机栏会显示「节点 · 路由」。
  - 轮询域名（如 `lumi.csc.fi`）也固定在同一个节点：会话记下这次 TCP 实际连到的 IP（`Session::address`，经 `Connection::address` 拿到），重连先直接连这个 IP，主机密钥仍按域名校验；这个 IP 不通时再重新解析域名。只适用于直连；跳板机、隧道或代理由对方解析域名。走系统 OpenSSH（ControlMaster）的主机不固定 IP。有集成测试和单元测试。
- **12** 一台主机可以写多个地址：主机名里用逗号分隔，例如 `a.example, b.example`。拨号时按顺序试；遇到拒绝、用户取消或要求登录时就停下，不再试下一个。没改同步的库格式。
- **13**
  - 同一主机的新标签页、文件浏览器、端口转发原本就共用一个登录。
  - 新增：最后一个标签页关掉后，这个登录再保留 10 分钟，10 分钟内重开同一台主机不用重新登录（`hosting/kept.rs`）。只限 SSH，并且主机允许复用连接。
- **14** Tailscale：
  - 先问服务器支持哪些登录方式；服务器直接放行（Tailscale SSH）就不再要密码。
  - `.ts.net` 名字和 100.64.0.0/10 地址在拨号前不先问密码。
  - 服务器发来的公告里如果有 https 登录链接（Tailscale 的 check 模式），会弹对话框问要不要打开。
- **18** 主机指定了密钥文件时，系统 ssh 的那条路径加上 `-i 密钥 -o IdentitiesOnly=yes`，ssh-agent 里的其他密钥不会被逐个试。
- **19** 安全键盘输入：光标停在 password / passphrase / PIN 提示后面时，开启 Mac 的安全键盘输入，主机栏显示一把锁。
- **20** 连接被拒（登录被拒，或握手前就被断开）时，Could Not Connect 多一个按钮「My Address」。按下后向公共 STUN 服务器（Cloudflare，备用 Google）发一个 binding 请求，把本机的公网地址补进对话框。只有用户按了才发，除请求本身外不发送任何内容（`desktop/core/src/public_address.rs`）。没有对真实服务器跑过，只测了编解码。
- **21** 地址栏能拆开粘贴进来的 `ssh -p 2222 ada@host`、`ada@host:2222`、`ssh://…`；同时注册了 `ssh://` 链接：库里已有这台主机就直接打开，没有就打开填好的「新建主机」。
- **22** 快捷指令：新增 App Intents 扩展（`apple/Extensions/Intents`，`scripts/app-intents.sh`），不经过 Xcode，自己跑 `appintentsmetadataprocessor`。
  - 提供「Connect to Host」：输入主机名，打开 `ssh://<名字>`；App 按主机名或任一地址找到这台主机。
  - 模拟器的快捷指令 App 里已经能看到 Tether ▸ Connect to Host。
  - 真机要给 `<bundle>.Intents` 配描述文件，没有就不打包这个扩展。
  - 「Run Command」：给主机和命令，打开 `tether://run?host=…&command=…`。App 先问「Run on <主机>?」并显示整条命令，按 Run 才在新终端里运行，像 `ssh -t host 命令` 那样替代 shell，命令结束终端也结束；重连回来的是普通 shell。SDK 的 `Dial::command`、`Connection::shell_recorded`、`SshClient::connect_recorded` 和 `Session::shell` 都能接一条命令。Mac 也注册了 `tether://`。
  - 模拟器里打开这种链接会先出现系统的「Open in "Tether"?」；之后的点按没有驱动（需要 XCUITest），由单元测试覆盖。
  - 原来开终端的那个动作改名为「Run in Terminal」。
  - 新增在 App 进程里运行的三个动作（`Decisions/0037` 第 1 部分）：
    - 「Run Command」：不开终端跑一次命令，把输出交回快捷指令；退出码不为 0 时动作失败，并带上 stderr。
    - 「Upload File」：把文件传到主机上的某个目录，同名文件不覆盖。
    - 「Download File」：从主机取回一个文件。
  - 这三个动作优先用已有的终端登录或保留的登录；都没有时自己登录，用完后保留 10 分钟。窗口不在前台时不弹任何问题，需要提问的登录会提示「Open Tether to log in to …」。iPhone 上运行时把 App 调到前台。
  - 已验证：元数据写进了 Mac 和 iPhone 的包里；加载服务库后（包括 release 剥离后），系统能按名字找到这三个类型；本机连接上的运行、上传和下载都有测试。还没有在快捷指令 App 里实际点过。
- **23** 终端里有 OSC 9;4 进度时，在 iPhone 上显示为 Live Activity；点它就回到那个终端。
- **25** 原本就有：自动隐藏、菜单栏图标、记住大小；「钉住」就是把自动隐藏关掉。
- **26** Quick Select（⇧⌘Space，在 Edit 菜单里）：
  - 屏幕上的链接、路径、commit hash 和 IPv4 地址都会盖上字母。
  - 按字母复制；按 ⇧+字母打开链接。
  - Esc 或屏幕有新输出时退出。
- **27** 端口插件：后台出现新的监听端口、而端口面板没打开时，它的图标会变成一盏亮着的蓝灯，打开面板后灭掉。
- **28** 广播输入（⌥⌘I，在 Terminal 菜单里）：在这个标签页的一个分屏里打字，会同时送到其他分屏，主机栏会亮一个图标。
- **29** 设置 ▸ History ▸ Reopen Tabs at Launch：启动时把上次没关的标签页重新打开。默认关闭。
- **15** Handoff 走 Tailscale 或隧道（`Decisions/0034`，已 accepted）：
  - Mac 开了 Handoff 时运行 `tailscale status --json`，把 tailnet 名字和局域网地址一起放进 Handoff，手机按顺序试。
  - 设置 ▸ General ▸ Other Devices 可以填一个隧道主机名。直连都失败、不是被拒时，手机改走这个隧道。
- **16** 设备绑定的密钥（`Decisions/0035`，已 accepted）：
  - 主机的 Authorize Another Device 页多了「Install This Device’s Key」。它在 Secure Enclave 里生成一把 P-256 密钥（签名要 Touch ID 或密码，不能导出），然后像别的设备的公钥一样装到服务器上，记录照旧同步、按设备移除。
  - 主机的授权里有本机这把公钥时，登录先用它签名。取消 Touch ID 就等于取消登录。
  - Mac 上这类主机改用内置客户端登录，和钥匙串里的密钥一样；没有做给系统 ssh 用的 agent socket，原因写在 ADR 里。
  - 签名链路用软件密钥代替 Enclave 测过；Enclave 本身要团队签名的版本才能用，没有在测试里碰。FIDO2 没做。
- **17** SSH 证书（`Decisions/0036`，已 accepted）：
  - 密钥文件旁边的 `<key>-cert.pub` 会随密钥一起提供给服务器。
  - 证书过期时，拨号前就拒绝，并说明过期日期；主机页在密钥下显示「Certificate: Until … / Expired … / No Expiry」。
  - `known_hosts` 里的 `@cert-authority` 行会被读取：主机证书由其中的 CA 签发、名字对得上时，直接信任，不再问；证书有问题就拒绝，并说明原因。
  - 还没做：钥匙串里保存的密钥没有证书，所以证书随库同步、导入时一并带上都还没有。

没做，原因：

- **24** File Provider（`Decisions/0037` 第 2 部分）：Mac 和 iPhone 共用一个扩展。
  - 桌面端把可以直连的主机写成一份快照，存进 App 自己的钥匙串组。快照里有地址、密钥文件、已信任的主机密钥，以及密码和验证码种子所在的钥匙串条目。
  - 扩展 `apple/Extensions/FileProvider` 签进同一个钥匙串组。它对主机做的所有事都在 Rust 静态库 `desktop/file-provider` 里，经一个 C 入口调用。
  - 遇到需要提问的情况（新的主机密钥、存下来的答案答不了的问题、登录被拒）就提示「Open Tether to log in to …」。
  - iPhone 模拟器上端到端跑过：在本机回环上起了一个真的 `sshd`，用密钥文件登录、主机密钥事先信任过。「文件」App 列出了主目录和里面的文件夹，也能打开里面的文件。第一次打开某台主机的位置时，系统会问一次「Turn On」。
  - iPhone 真机用团队的通配签名文件签扩展。
  - Mac 卡在签名：要先在开发者账号里同意新的许可协议，Xcode 才能给 `Roy-Kid.Tether.FileProvider` 生成签名文件。没有这个文件，构建时不会带上扩展，所以还没在 Finder 里跑过。

## 不做，以及原因

- **mosh 和 Eternal Terminal**：要在服务器上装东西；mosh 没有端口转发和 agent 转发，
  也没有成熟的 Rust 实现可以组合。第 11 项的"自动重连加 tmux"覆盖大部分需求。
  mosh 那种在慢网络上先显示本地回显的做法（预测回显），等 1.0 之后再评估。
- **账号、订阅、AI 推销**：调研中被抱怨最多的就是这三样（Blink 的升级倒计时，Termius 推 AI，Warp 的登录墙）。不做。
- **SSHFP**：发布率大约万分之一，价值低。
- **拖空格键移动光标（第 9 项）**：你决定不做，按键栏方向键的拖动已经覆盖这个需求。
- **会话录制和堡垒机（Teleport、Warpgate）**：不是这个产品要解决的问题。
- **无障碍、iPad**：按已定的安排推迟。

## 建议顺序

1. P0 的 1–4：改动小，下次打开 LUMI 就能用上。
2. 第 6 项 OSC 133 → 第 5 项搜索 → 第 7 项通知：一条依赖链，补齐终端基础。
3. 第 9、10 项手机触控和按键栏，加上第 11 项自动重连：iPhone 端最大的痛点。
4. 第 12、13 项：HPC 用户会明显感到变化。
5. 第 15–17 项先写 ADR，再动手。

## 来源（节选）

- Termius：<https://docs.termius.com/changelog/ios>、<https://termius.com/blog/ssh-id-passkeys-for-ssh>、
  <https://docs.termius.com/help-center/faq/how-can-i-keep-termius-sessions-alive-in-the-background-on-ios-ipados>
- Blink：<https://docs.blink.sh/basics/notifications>、<https://docs.blink.sh/advanced/webauthn>
- Secure ShellFish：<https://secureshellfish.app/help/>、<https://secureshellfish.app/help/widgets>
- Echo：<https://replay.software/help/echo/mosh>、<https://news.ycombinator.com/item?id=47064787>
- Pocketty：<https://news.ycombinator.com/item?id=50009634>
- Ghostty：<https://ghostty.org/docs/install/release-notes/1-3-0>、<https://ghostty.org/docs/install/release-notes/1-4-0>
- iTerm2：<https://iterm2.com/documentation-shell-integration.html>、<https://iterm2.com/documentation-tmux-integration.html>
- Windows Terminal：<https://learn.microsoft.com/en-us/windows/terminal/tutorials/shell-integration>
- WezTerm：<https://wezterm.org/quickselect.html>
- Wave：<https://docs.waveterm.dev/durable-sessions>
- Tailscale SSH：<https://tailscale.com/docs/features/tailscale-ssh>
- mosh：<https://mosh.org/mosh-paper.pdf>
- LUMI：<https://docs.lumi-supercomputer.eu/firststeps/loggingin>；CSC：<https://docs.csc.fi/support/wn/comp-new/>；
  NSC：<https://nsc.liu.se/support/2fa/power-user/>；PDC：<https://support.pdc.kth.se/doc/login/ssh_login/>
- PerSourcePenalties：<https://lists.mindrot.org/pipermail/openssh-unix-dev/2025-September/042118.html>
