# 云姬设置（Windows 版）· Rust 重写版

> 纯 Rust / egui 重写的「云姬设置（Windows 版）」，用于在 PC 上直接调节小尾巴 / 耳放的硬件参数与均衡器。
> **本项目是第三方非官方开源工具**，与「云姬」及各音频硬件品牌官方均无任何商业关联；品牌与型号名称仅用于指示硬件兼容性，其商标权归原权利人所有。

- **版本**：`v2.0.0`（窗口标题：`云姬设置 v2.0.0（非官方 Windows 版）`）
- **协议基准**：官方安卓版 `v1.7.6`；界面与设备识别对齐安卓 `2.1`
- **功能对等**：Python / PySide6 版 `v1.7.6.2`
- **技术栈**：Rust（edition 2024）+ `eframe` / `egui 0.32.3`（glow 渲染）+ `rusb` / `hidapi` + `tiny-skia` / `ab_glyph`（分享图）+ `image` / `arboard` / `rfd`

---

## 一、项目简介

旧版是用 Python + PySide6 写的桌面工具，运行时依赖 Python 解释器与 Qt。Rust 重写版把整套东西编进**一个原生可执行文件** `YunjiSettings.exe`：

- 不依赖 Python、Qt、WebView 或任何运行库；
- 界面层用 egui 自绘，采用统一的浅色中性主题（`#F2F2F2` 页底 / 白卡 / `#1C1C1C` 主文字 / `#8A8A8A` 次级文字 / `#E0E0E0` 分割线，状态绿 `#12DD00` 仅用于状态圆点，错误红 `#DA3333`），设备列表与操作入口按安卓 2.1 的新版式重做；
- 协议层、算法层、存储层、USB 层全部用 Rust 重新实现，行为以旧版为准，并修掉了一批旧版缺陷（见第五节）；
- 内嵌全部资源（产品表、设备描述符表、目标曲线、EZEQ 配置 / 模板 / 帮助文本、图标），同时支持用 `%APPDATA%\YunjiSettings\assets-override\` 覆盖。

---

## 二、主要功能

### 1. 设备列表与连接

- 后台线程每 1.5 s 扫描一次（进入设备页后放慢到 5 s，窗口最小化暂停），列表实时刷新，UI 线程不做 USB 枚举。
- 每台设备显示图标、名称、状态（`已连接` / `未连接`）。离线设备来自历史记录（`device_list.json`），可以点进去删除。
- 右上角 `≡` 菜单：**关于** / **编辑**（删除模式，点击离线设备可移除历史记录）/ **模拟设备模式**。
- 扫描失败时顶部显示红色横幅 `设备扫描异常：<原因>`，保留上一次的列表，扫描恢复后横幅自动消失。
- 热插拔：连续 3 次扫描看不到设备才判定断开（约 4.5 s 容忍枚举抖动）；断开后关闭会话、回到列表并提示「设备已断开」。
- 打开真机在后台线程进行，不卡界面；失败弹「连接失败」，旋润给出 Zadig 安装 WinUSB 的五步指引，TTGK 给出两条排查项。
- **兼容型号**：内嵌产品表（`assets/product-list/product-list.json`）与设备描述符表（`assets/product-list/device-descriptors.json`）与安卓 2.1 一致，共 **9 款**：
  - TTGK（USB HID，免驱）：`#TEST_DEVICE#`（13058:17377，cb5100）、凌云剑（17388，cb5100）、青云剑（17169，cb5100）、Q25（4687，cb1200）、S03（49685，cb1200，描述符版本 2）、云中剑（4678，cb1200）；
  - 旋润（USB 控制传输，需 WinUSB）：You Got Me（12230:61691）、YUNJI43198PRO（61692）、YUNJI43198ULTRA（61693），芯片 43198。
  - 界面按设备描述符的能力（`capabilities`）决定设置卡显示哪些行，按操作入口（`operationEntries`）生成高级卡入口：
    - cb5100 三款（`#TEST_DEVICE#` / 凌云剑 / 青云剑）：音量、麦克风、音量平衡、高增益、LED，并可进入 滤波器 / 金耳朵调音（EZEQ）/ 大师专业调音（ProEQ）；
    - Q25、云中剑、S03：只有音量、麦克风与 EQ 入口（无平衡 / 增益 / LED / 滤波器）；Q25、云中剑为 金耳朵调音 + 大师专业调音，S03 为 大师专业调音，另有「厂商预设」入口，点击提示「该功能将在后续版本开放」；
    - 旋润 3 款：音量、平衡、增益、滤波器、LED、防插拔噪音，无麦克风与 EQ 入口。
  - **麦克风半档读回**：描述符 `adc_volume.roundHalfDbReadbackUp=true` 的机型（凌云剑、青云剑、Q25、S03）读回值恰为 x.5 dB 时向上取整，其余机型向下取整。
  - 遇到表外新机型仍可把改好的 `product-list.json` / `device-descriptors.json` 放进 `assets-override/product-list/` 扩展，无需重编译。
- **多 HID 接口机型**：TTGK 打开时遍历该设备全部 HID 接口（厂商页 0xFF00 优先），以「读固件 0x0C」是否返回 `[0x4B, 0x80, 0x0C]` 来锁定真正的调音接口；全部无应答时才退回首个可打开接口，再失败走 WinUSB 通道。
- **模拟设备模式**内置 3 台无硬件设备：`模拟·YUNJI43198ULTRA`（旋润）、`模拟·Q25`（TTGK cb1200）、`模拟·凌云剑`（TTGK cb5100），与旧版协议模拟器同源，可完整体验全部功能。

### 2. 旋润设备页（XuanRun，VID 12230）

- 硬件音量 0–60（默认 20，按 61 项码表换算设备码）
- 音量平衡 0–36（默认 18，显示 `L{n}` / `R{n}` / `0`）
- 增益（高 / 低）、LED（开 / 关）、防插拔噪音（开 / 关）
- 「高级」卡片：固件版本（`Rev. n`）与「滤波器」入口行 → 滤波器模式页
- 滑块松手 / 点 ± 才写设备；读失败显示真实原因 + 「重试连接」（先恢复句柄再重读）

### 3. TTGK 设备页（VID 13058）

- 设置卡逐行按设备描述符的能力（`capabilities`）显示，无对应能力的机型不显示该行，相邻分隔线随显隐自动调整：
  - 音量增益（cb5100 为 0–+60，cb1200 为 −8–+4）
  - 麦克风 −30–+30（仅具备 `adc_volume` 能力的机型）
  - 音量平衡、高增益、LED（仅具备对应能力的机型）
- 固件版本行
- 高级区按描述符的 `operationEntries` 顺序生成入口行：**滤波器**、**金耳朵调音（EZEQ）**、**大师专业调音（ProEQ）**；`entry_dac_eq_preset`（S03 厂商预设）与 `entry_dac_database` 点击提示「该功能将在后续版本开放」；`component_*` 类入口（设置行 / 设备信息）不进入高级区
- 读取成功会把 `volNow / micVolNow / firm`（cb5100 另加 `balanceNow / gainLevel / led`）写入 `device_settings.json`

### 4. 滤波器模式页

- 5 档：低延迟陡降 / 相位补偿陡降 / 低延迟缓降 / 相位补偿缓降 / 无过采样
- 进入即读取当前档并显示空心 / 实心标记，每档附频响示意小图（`icons/pic_filter_mode1..5.png`）；点击其它档位立即写入，成功提示 `已切换滤波器：<名称>`

### 5. 简易均衡器 EZEQ（仅 TTGK）

- 音乐模式 / 游戏模式两套配置，各 8 个固定频点（频率 / Q / 名称来自 `ezeq-config/*.json`）
- 8 个圆形数值钮（2 列 × 4 行）：**单击输入数值 / 右键（或双击）归零 / 滚轮微调**（一格 0.1 dB，一次滚动两格及以上 1.0 dB），范围 -12.0–+12.0 dB
- 右侧 7 个按钮：帮助（正文 + 彩色高亮块）、HiFi调音（音乐模式）、游戏调音（游戏模式）、重置数值、随机模板（按芯片 `cb1200` / `cb5100` 与当前模式取模板）、保存预设、加载预设
- 数值改动后 350 ms 去抖上传；重置数值、随机模板、加载预设、导入则立即上传
- 预设 64 槽（`v{vid}_p{pid}_eq_ez.json`，含 `presetName / configName / values`），右键槽位可删除（需确认）
- 导入：先确认覆盖，再粘贴 `{"configName":"music","values":[...]}`；导出：只读 JSON 文本可复制到剪贴板

### 6. 参数均衡器 ProEQ（仅 TTGK）

- 8 段：频率 / Q / 增益（-12.0–+12.0 dB，0.1 dB 步进）；竖向滑块拖动实时更新增益与曲线，松手才上传；点 Q / 频率 / 增益标签弹出数值输入（带范围校验与「相邻频点过近」提示）
- 曲线控件（只读展示，不可在曲线上拖动）：对数频率轴 20 Hz–20 kHz（刻度 20 / 50 / 100 / 200 / 500 / 1k / 2k / 5k / 10k / 20k）、纵轴 -12–+12 dB（刻度 ±12 / ±6 / 0）、网格、0 dB 轴线、主曲线、8 个频段标记（位于各自频率与增益处）、悬停读数（竖向虚线 + 圆点 + 气泡：`频率 Hz` / `EQ ±x.x dB` / 选了目标曲线时追加 `目标 ±x.x dB` 与 `偏差 ±x.x dB`）
- **整体音量偏移** -8–+4（滑块 0–12 映射），350 ms 去抖上传；文案提醒「若增益过大产生爆音，请调整至0或更低」
- **增益补偿**：按当前曲线峰值增益自动把偏移设到 `-ceil(峰值)` 并钳制在 -8 dB；无正增益时弹「当前曲线无正增益，无需补偿」，超过下限时弹「无法完全补偿」说明
- **目标曲线**下拉：不显示 + 3 条内置（Harman 入耳式 2019 / Harman 头戴式 2018 / AutoEq 入耳式（中性）），叠加青色虚线并在悬停读数中给出偏差
- **旁通（A/B）**：工具栏「旁通」按钮或**按住空格**（仅当没有弹窗、没有文本输入框聚焦、窗口有焦点时生效）临时把 EQ 置为平直并立即上传，松开 / 再点一次恢复并立即上传；旁通中工具栏显示红色「已旁通」、工具栏「导入」置灰禁用，8 段滑块与标签、整体偏移滑块、增益补偿、下方操作区按钮全部禁用；离开页面（返回）前若仍处于旁通，会先恢复原曲线并立即上传，保存过的 UI 状态始终是原曲线
- **滤波器类型（实验性）**：默认隐藏；点击后先弹确认，同意才显示 `峰 / 低 / 高` 标签并可循环切换（`峰值 → 低架 → 高架 → 峰值`）；再次点击隐藏。开关关闭时上传/打包一律按「峰值」处理
- **恢复出厂设置**：只重置 8 段增益与整体偏移并上传。带 `proEqWorkspaceResetTemplate` 的机型（S03）套用其八段模板（频率 20 / 180 / 500 / 2000 / 4000 / 6000 / 6500 / 16000 Hz，Q 2.2 / 0.75 / 1 / 2 / 1.6 / 6 / 3.5 / 3.5，增益 +2 / −8 / −5 / −6 / +3 / −10 / −9 / +5 dB）并把整体偏移清零；其余机型把 8 段增益与整体偏移清零，保留频率 / Q / 类型 / 名称
- **保存至文件 / 从文件加载**：即应用内 64 槽预设（4 列 16 行，左键保存或加载，右键删除需确认；加载需再确认）；命名不能为空
- **导入 EQ**（工具栏「导入」）：支持 4 种格式，自动识别
  - Equalizer APO（`Filter 1: ON PK Fc 105 Hz Gain -3.2 dB Q 0.70` …）
  - GraphicEQ（`GraphicEQ: 20 -3.5; 25 -3.2; …`）
  - Wavelet（`{"graphicEQ": [[20,-3.5], …]}`）
  - 本工具 JSON（`{"bands":[…],"offset":0}`）
  - ≤ 8 段参数式直接采用并规范化频点（提示 `导入成功（n 段）`）；否则自动拟合为 8 段（提示 `导入成功（n 段，拟合误差 x.xx dB）`）；`Preamp` / `offset` 转成整体偏移（钳制 -8–+4）；导入后立即上传
- **导出 EQ**（工具栏「导出」）：`{"bands":[{"freq","q","gain","type"}×8],"offset":n}` 只读 JSON，「复制到剪贴板」并提示「已复制到剪贴板」
- **导出分享图**：默认文件名 `YunjiEQ_<设备名>.png`，弹出系统保存对话框；输出 960×720 PNG（标题、设备名、时间戳、图例、网格刻度、0 dB 虚线、目标虚线、主曲线、8 个频段标记、5 列参数表、整体偏移与峰值增益、两行页脚）
- 预设 64 槽（`v{vid}_p{pid}_eq.json` 的 `eqDataList`）；UI 状态（当前 8 段数据）自动存 `v{vid}_p{pid}_pro_ui.json`

### 7. 关于页

- Logo（`icons/logo_yunji_launch_light.png`，缺失时依次回退 `logo_project.png` / `app.ico`）、项目名 `YunjiSettings Windows Port`、版本行 `版本：2.0.0`、版权行 `版权所有 云姬®`
- 「检查 GitHub 新版本」：后台查询 GitHub Releases（8 s 超时），三种结果弹窗（失败含原因与 Releases 链接 / 已是最新 / 发现新版本 + 更新日志原文）
- 4 个链接行：GitHub 开源仓库、Releases 发布页、问题反馈 (Issues)、硬件协议文档
- 开源许可证 (MIT)、免责与版权声明两个弹窗
- 底部提示：`本项目为独立开源移植工具，与各音频硬件品牌官方无商业关联。`

### 8. 全局

- **首次启动声明**：未同意（或 `notice_version` 不是 1）时只显示声明弹窗；「同意并继续」写入 `notice.json` 后进入主界面，「退出程序」直接退出且不写记录
- 浅色主题恒定（不跟随系统暗色）；中文字体自动从系统加载（微软雅黑 / 微软正黑 / 黑体 / 宋体，或覆盖目录的自定义字体），全部缺失时列表页顶部给出持久提示
- 单槽 Toast：同一时刻只显示一条（新提示覆盖旧提示），水平居中、位于窗口约 78% 高度处，2.2 s 后自动消失；模态弹窗打开期间背景不可交互
- 界面文案为简体中文（含 EZEQ 模板资源缺失时的中文兜底提示）

---

## 三、环境要求

| 项目 | 要求 |
|---|---|
| 操作系统 | Windows 10 或更高（64 位） |
| 编译工具链 | Rust 稳定版（支持 edition 2024，建议 1.85+），用 [rustup](https://rustup.rs) 安装 |
| C/C++ 链接器 | MSVC 构建工具（Visual Studio Build Tools，勾选「使用 C++ 的桌面开发」） |
| 其它 | 无需 Python / Qt；`rusb` 已启用 `vendored`，libusb 随构建编译，无需单独安装；发布版静态链接 C 运行库，目标机器无需安装 VC++ 可再发行包 |
| 运行期驱动 | TTGK 优先走免驱 HID；TTGK 的 WinUSB 备用通道与旋润的调音通道需要 WinUSB 驱动（可用 Zadig 一次性安装） |

---

## 四、构建、运行与自检

### 构建

```powershell
cd rust

# 调试构建 → target\debug\YunjiSettings.exe
cargo build

# 单元测试（协议打包、EQ 计算、导入解析与拟合、存储、模拟器、渲染等）
cargo test --lib

# 发布构建 → target\release\YunjiSettings.exe
cargo build --release
```

发布配置（`Cargo.toml`）：`opt-level = 3`、`lto = "thin"`、`strip = true`、`codegen-units = 1`，产出一个体积较小的单文件 exe。

仓库内置 `.cargo/config.toml`，为 `x86_64-pc-windows-msvc` 开启 `-C target-feature=+crt-static`：exe 静态链接 C 运行库，不依赖 `VCRUNTIME140.dll`，拷到没装 VC++ 运行库的 Windows 10/11 也能直接运行（v2.0.0 发布版约 9.4 MB）。

当前基线（v2.0.0）：`cargo build` 0 警告；`cargo test --lib` 393 项全部通过；`--smoke` 75/75 通过。

### 运行

```powershell
.\target\release\YunjiSettings.exe
```

- 不带参数启动界面；**只识别 `--smoke` 一个命令行开关**（其它参数一律忽略并按正常启动界面处理）。
- 窗口默认 500×840，最小 420×640，居中启动，可自由缩放；标题 `云姬设置 v2.0.0（非官方 Windows 版）`；窗口图标来自内嵌的 `icons/ic_launcher.png`（缺失时回退 `icons/logo_project.png`）。
- 日志写在 `%APPDATA%\YunjiSettings\logs\yunji.log`（单文件 512 KB 轮转，保留 3 份备份；崩溃 panic 也会写进日志）。
- 发布构建带了 `windows_subsystem = "windows"`（不弹黑框控制台），因此**从控制台运行 release 版时看不到 `println!` 文本**；要看输出请用 debug 版，或把输出重定向到文件（`YunjiSettings.exe --smoke > smoke.txt`，重定向时 release 版同样能拿到文本与退出码）。

### `--smoke` 无窗口自检

```powershell
.\target\debug\YunjiSettings.exe --smoke
# 发布版（输出重定向到文件时同样可见）：
.\target\release\YunjiSettings.exe --smoke > smoke.txt; echo $LASTEXITCODE
```

不创建窗口、不弹任何对话框。启动时**先把进程的 `APPDATA` 环境变量指向 `%TEMP%\yunji-settings-smoke-<pid>`**（先于日志与存储初始化），所以不会读写真实的 `%APPDATA%\YunjiSettings\`、也不会写入首启声明；结束时尽力删除该临时目录。共 75 项检查，分 11 组：

| 组 | 项数 | 检查名（`[smoke] PASS <name>` 中的 name） |
|---|---:|---|
| 内嵌资源与版本 | 15 | `assets.count`（内嵌资源 ≥ 50 个，代码内检查阈值 ≥ 17 个）、12 个具名资源（4 个图标 + 产品表 + `targets/harman_ie2019.json` + EZEQ 配置/帮助/模板抽样 6 个）、`config.version`（版本号 2.0.0 且标题非空）、`storage.appdata_redirect`（数据目录确实落在临时目录下） |
| 配置存储 | 6 | `state.notice.default` / `state.notice.agreed` / `state.devices.remember` / `state.device_settings` / `state.devices.forget` / `state.notice.persist`（在临时子目录 `state/` 里用独立 `AppState` 跑读写往返与重开持久化） |
| EQ 数据与打包 | 7 | `eqdata.packet.len`（37 字节）/ `eqdata.packet.header` / `eqdata.packet.checked`（越界索引返回 None）/ `eqdata.packet.default_fields` / `eqdata.packet.offset`（offset 字节随数据变化）/ `eqdata.response_curve`（默认平直曲线幅值 < 0.05 dB）/ `eqdata.peak_gain`（默认峰值 ≈ 0） |
| 导入解析与拟合 | 4 | `eqformat.graphic_eq`、`eqformat.apo`（含 Preamp 识别）、`fitting.graphic`（拟合结果长度/有限性）、`fitting.to_eq_data`（恒 8 段、频点严格递增且在 20–20000） |
| EZEQ 资源与目标曲线 | 10 | `templates.ezeq_config.music/game`、`templates.ezeq_help.music/game`、`templates.ezeq_templates.{cb1200,cb5100}.{music,game}`（4 项）、`targets.list`（≥ 3 条）、`targets.load` |
| 预设 | 5 | `presets.proeq.add` / `presets.proeq.delete`（槽位清空为 `{}` 不移位、槽数不变）/ `presets.proeq.reload`（重读后已删槽不复活）/ `presets.ezeq.add` / `presets.ezeq.delete` |
| 设备描述符 | 3 | `descriptor.count`（描述符表恰为 9 份）、`descriptor.s03`（S03 有「厂商预设」入口、无金耳朵入口、麦克风半档向上取整开启、重置模板为 8 段）、`descriptor.round`（凌云剑 `roundHalfDbReadbackUp=true`、青云剑 `false`） |
| TTGK 模拟器 | 15 | cb5100 共 8 项：`read_all` / `vol_clamp_to_max`（写 60 被钳到 0）/ `vol_min`（-60）/ `mic`（写 -30 读回 -30）/ `extra_controls`（平衡 10、增益 1、LED 1）/ `upload_eq`（返回已确认）/ `filter`（写 2 读回 2）/ `recover`。cb1200 共 7 项：同上但无 `extra_controls`，音量写 60 被钳到 +4、下限 -8 |
| 旋润模拟器 | 4 | `sim.xuanrun.read_all`、`sim.xuanrun.set_controls`（写音量 20 / 平衡 18 / 增益 / LED / 防插拔并读回验证）、`sim.xuanrun.filter`（写 3 读回 3）、`sim.xuanrun.recover` |
| 分享图 | 4 | `share_card.png_signature`（PNG 魔数）、`share_card.dimensions`（解码后 960×720）、`share_card.save_png`（写到临时目录且体积 > 1 KB）、`share_card.no_target`（不指定目标曲线也能渲染）；若 PNG 解码失败会额外出现一行 `share_card.decode` FAIL |
| 服务器逻辑 | 2 | `server.version_newer`（5 组用例：`v1.7.10>1.7.9`、`2.0.0>1.7.6`、相等、`1.7.6<1.7.6.2`、`-beta.1` 不算更新）、`server.error_message`（失败文案与 API 地址常量非空） |

输出格式（每项一行，成功只打印名字，失败才会带 ` — 详情`）：

```text
[smoke] PASS assets.count
[smoke] PASS config.version
…
[smoke] FAIL <name> — <失败详情>
[smoke] 汇总：75 项通过，0 项失败（共 75 项）
```

**全部通过时退出码为 0，任一失败为 1**，可直接用于 CI 或发布前检查。自检全程不联网、不打开任何设备句柄（只使用 `usb/simulator.rs` 的协议模拟器）。本构建没有 `--smoke-gui` 之类的自动界面模式。

---

## 五、数据目录与资源覆盖机制

### 数据目录：`%APPDATA%\YunjiSettings\`

| 文件 | 作用 |
|---|---|
| `notice.json` | 首启声明状态：`{"agreed": true, "notice_version": 1}` |
| `device_list.json` | 已知设备历史（离线设备占位行），`{"data":[{"id":"<pid>","vid":"<vid>","name":"..."}]}` |
| `device_settings.json` | 每台设备上次读到的设置，键为 `<设备名>_<pid>` |
| `v{vid}_p{pid}_eq.json` | ProEQ 预设：`{"vender","product","eqDataList":[…64 槽…]}` |
| `v{vid}_p{pid}_pro_ui.json` | ProEQ 界面状态（上次编辑的 8 段数据） |
| `v{vid}_p{pid}_eq_ez.json` | EZEQ 预设：`{"vid","pid","customPresets":[{"presetName","configName","values":[8]}]}` |
| `v{vid}_p{pid}_ez_ui.json` | EZEQ 界面状态（`selectingBasicConfig` + `ctrlButtonValues`） |
| `logs\yunji.log` | 运行日志 |

约定：

- 文件格式与安卓版一致，可以把手机上的预设文件拷到 PC 或用回手机（文件名 `v{vid}_p{pid}_…` 相同即可互导）。
- 预设数组下标就是槽位号（0–63），**删除 = 该槽清空为 `{}`，其它槽号不变**；写入靠后的槽位时前面的空位用 `{}` 补齐。
- 所有 JSON 采用「先写临时文件再替换」的原子写；读到损坏的文件会先改名备份（如 `device_list.json.corrupt-20260101-043000`）再回退默认值，不会导致程序打不开或整份数据丢失。

### 资源覆盖：`%APPDATA%\YunjiSettings\assets-override\`

把与内嵌资源**同相对路径**的文件放到 `%APPDATA%\YunjiSettings\assets-override\` 下即可覆盖内嵌版本（先读覆盖目录，找不到再用内嵌）：

```text
%APPDATA%\YunjiSettings\assets-override\
├── fonts\font.ttf | font.ttc | font.otf        ← 自定义中文字体（优先于系统字体）
├── icons\...                                    ← 图标（如 ic_dev_default.png、logo_project.png）
├── product-list\product-list.json | device-descriptors.json  ← 设备产品表 / 设备描述符表
├── targets\*.json                               ← 目标曲线
├── ezeq-config\music.json | game.json           ← EZEQ 频点配置
├── ezeq-template\5100-music.json …              ← EZEQ 随机模板
└── ezeq-help\music.json | game.json             ← EZEQ 帮助文本
```

删除覆盖文件即可恢复内嵌默认。产品表、设备描述符表、目标曲线、模板、帮助文本在进程内有缓存，**修改后需重启程序生效**；字体与图标在启动时加载。非法 / 不存在的相对路径（含 `..`）会被拒绝。

---

## 六、相对 Python 版修复的问题

以下都是用户能直接感知的改动（逐条审计明细不随本仓库分发）：

1. **实验性滤波器不再「偷偷」生效**：旧版只要 EQ 数据里带了低架 / 高架类型（例如导入的文件），即使界面开关没开也会把非常规类型字节写进设备，极端参数下可能出怪声。新版在开关关闭时打包一律按「峰值」处理；要启用必须先经过确认弹窗，并且只在实验开关打开时才显示 `峰 / 低 / 高` 标签。
2. **导入的数值不会再越界**：增益超过 ±12 dB、Q 超出 0.1–20、频点不递增或超出 20 Hz–20 kHz 时，统一钳制 / 规范成设备能接受的 8 段（旧版会把 +15 dB、Q=99 这类值原样写进设备包）。手动改频率时若相邻频点太近，会提示「相邻频点过近，无法调整」而不是写出非法数据。
3. **增益补偿（防削波）真正补到位**：改为向上取整（峰值 +3.4 dB → 偏移 -4 dB）。旧版四舍五入到 -3 dB，还提示「已设置 -3 dB」，实际仍剩 +0.4 dB 可能削波；只有峰值确实超过 -8 dB 下限时才弹「无法完全补偿」。
4. **改完 EQ 立刻返回、甚至直接关窗也不会丢写入**：旧版改动后 350 ms 才上传，这期间点返回，定时器随页面销毁，结果是「界面显示改了、设备没改」。新版在返回上一页前会把待发的上传补发出去（ProEQ / EZEQ 两页都如此），旁通中则先恢复原曲线并立即上传；直接关闭窗口时同样会先补发最后一次上传，并最多等待 3 秒让后台 IO 线程把它发完再退出。
5. **旁通（A/B 对比）更安全**：旁通期间锁定其它编辑；按住空格临时旁通后，松手（包括窗口失焦）一定会恢复原曲线并立即上传；离开页面或设备热插拔断开前自动恢复，不会把设备留在「全平直」状态；空格也不会顺手触发别的按钮。
6. **EZEQ 上传「写入成功但确认失败」不再静默**：与 ProEQ 一致提示「EQ 已写入，但生效确认失败，请手动调整一次音量」；EZEQ 导入 / 加载的数值同样钳制到 ±12 dB 并保留 1 位小数。
7. **圆钮的操作提示和实际行为对上了**：提示改为「单击输入数值 / 右键归零 / 滚轮微调」（旧版提示写的是左键 +1 / 右键 -1 / 双击输入，和实际行为完全不符）。
8. **读取设备失败能看清原因**：红色横幅显示真实错误信息，并出现「重试连接」按钮；重试会先尝试恢复失效句柄再重新读取；成功后错误横幅与重试按钮自动消失。读取失败也不再只弹一句「获取设备信息失败」就把原因丢掉。
9. **扫描异常横幅会自动消失**：旧版扫描失败后只显示、永不清除；新版扫描恢复后自动清除，并且扫描失败时保留上一次的设备列表，不会把列表清空。设备被拔出的判定也明确为「连续 3 次扫描都看不到」，避免 USB 枚举偶发抖动时误判断开。
10. **导出再导入不再丢整体偏移**：导出的 JSON 带 `offset`，旧版自己的导入只认 `preamp`，导出再导入会静默丢掉偏移 / 增益补偿。新版导入两者都认（`offset` 优先）。
11. **版本号统一**：旧版关于页写「移植自官方安卓版 v1.7.5」，而文档、README、安卓版都是 v1.7.6。新版单一来源：窗口标题 `云姬设置 v2.0.0（非官方 Windows 版）`，关于页版本行 `版本：2.0.0`，并另有一行版权说明 `版权所有 云姬®`。
12. **关闭会话 / 过期回调不再卡界面或串台**：每次连接都有代际号，会话关闭或设备拔出后，旧会话迟到的读取结果会被直接丢弃，不会刷到新页面上；关闭会话不再在界面线程里死等后台线程。关闭窗口时同步关闭会话并停止扫描线程。
13. **提示不重叠**：旧版多个 Toast 同时弹出会叠在同一个位置看不清；新版同一时刻只显示一条，新提示覆盖旧提示。
14. **写入边界保护**：TTGK 音量档位按芯片钳制（cb1200 只允许 -8–+4、cb5100 只允许 -60–0），不会因越界回绕成另一个看似合法的数值；上传 EQ 前校验数据必须恰好 8 段，不合格直接拒绝并报错，不会发出非法段包。
15. **实打实的细节修复**：设备图标缺失时回退到 `ic_dev_default.png`（旧版引用的 `ic_dev_null.png` 在仓库里根本不存在）；「检查更新」在后台线程请求、回到界面线程展示（旧版在工作线程里直接操作界面控件，可能崩溃）；存储原子写 + 损坏自动备份。

---

## 七、已知限制

- **真机验证依赖硬件**：自动化测试覆盖协议打包、EQ 系数与曲线、导入解析与拟合、模拟器往返、渲染与存储，但 HID / WinUSB 的实际读写、各型号固件差异仍需在真实设备上确认；TTGK 的 LED 读取等个别协议细节真机尚未完全验证（与旧版保持同一行为）。
- **驱动**：旋润设备必须安装 WinUSB 驱动（可用 Zadig）；TTGK 优先免驱 HID，失败后回退 WinUSB 通道。未装驱动时打开设备会弹「连接失败」并给出操作步骤。
- **旋润没有 EZEQ / ProEQ 入口**（与官方 App 一致，均衡器仅 TTGK 支持）；旋润也没有「读取 EQ 段」的界面。
- **分享图**：导出时弹出系统保存对话框，确认后**直接写入所选路径**（覆盖已有文件由对话框确认）；渲染需要可用中文字体，缺失时提示「未找到可用的中文字体」或「保存失败：…」。
- **EZEQ 切换音乐 / 游戏模式**：沿用官方 App 行为——切换后 8 个增益归零、只保存选择，不立即写设备，调整任一数值后才生效；两种模式共用一组增益值，不分别保存。
- **350 ms 去抖上传**：改完数值后 350 ms 内直接返回上一页，待发上传会在离开页面时补发；这 350 ms 内**直接关闭整个程序窗口**也不丢——退出前会按「离开页面」处理（旁通中先恢复原曲线），把最后一次上传排进会话队列，再最多等待 3 秒让后台 IO 线程把队列排空后关闭。仅当设备 3 秒内仍未处理完时才会放弃等待并在日志里记一条 warn（此时本地界面状态已保存，下次上传会带上该状态）。
- **旁通期间的工具栏「导入」**：旁通中工具栏「导入」按钮置灰禁用（点击无效、不弹导入框），避免导入结果在退出旁通时被原曲线快照覆盖；「导出」仍可查看 / 复制当前（平直）数据；退出旁通后「导入」自动恢复可用。
- **EZEQ 模板资源缺失时的兜底提示**：仅当 `ezeq-template` 资源为空或覆盖文件损坏时，随机模板按钮会提示中文「未找到可用模板」；此时 EZEQ 配置点数不为 8 也会回退到默认 8 段频点，而不是打不开页面。
- **同 VID:PID 的多台实体设备**在列表里合并为一行，热插拔也按 VID:PID 判定（与旧版一致）；模拟设备模式追加的 3 台模拟设备各自独立成行，不与真实设备合并。
- **覆盖资源的缓存**：`assets-override` 下的产品表、设备描述符表、目标曲线、EZEQ 配置 / 模板 / 帮助文本改动后需重启才生效（覆盖目录的字体在启动时加载）。
- **曲线显示**：曲线控件与分享图的纵轴固定 -12 dB–+12 dB，多段叠加超过 ±12 dB 的部分在曲线区裁剪显示（参数表与数值不受影响）；曲线不包含整体偏移（偏移是设备端整体增益，单独一行显示）。
- **未签名**：发布产物未做代码签名，首次运行可能触发 SmartScreen 提示；请从可信来源获取或自行构建。
- **仅支持 Windows 10+**：打开外部链接依赖系统 `cmd /C start`，USB 后端依赖 Windows 的 HID / WinUSB 实现。
- **无自动更新**：只在关于页提供「检查 GitHub 新版本」，跳转 Releases 页手动下载。
- **界面语言**：简体中文（EZEQ 模板缺失的兜底提示也已改为中文「未找到可用模板」）。

---

## 八、目录结构

```text
rust/
├── Cargo.toml / Cargo.lock
├── .cargo/config.toml               目标平台静态链接 C 运行库（+crt-static）
├── README.md
├── assets/                          内嵌资源（include 进 exe）
│   ├── ezeq-config/                 music.json / game.json（EZEQ 频点与名称）
│   ├── ezeq-help/                   music.json / game.json（帮助正文与高亮块）
│   ├── ezeq-template/               1200-*.json / 5100-*.json（随机模板）
│   ├── icons/                       app.ico、ic_launcher.png、logo_project.png、ic_dev_default.png、ic_back.png、ic_device_placeholder.png、device_*.png、ic_op_*.png、ezeq_*.png、logo_yunji_launch_*.png、pic_filter_mode1..5.png
│   ├── product-list/                product-list.json（VID:PID → 名称 / 图标 / 芯片）+ device-descriptors.json（设备描述符表：能力 / 操作入口 / 重置模板）
│   └── targets/                     harman_ie2019 / harman_oe2018 / autoeq_ie
└── src/
    ├── main.rs                      入口：`--smoke` 无窗口自检（75 项）、日志与 panic 钩子、窗口图标解码、eframe 启动
    ├── lib.rs                       库根（供单元测试与二进制共用）
    ├── config.rs                    常量与中文文案表（S 表）、版本号、码表
    ├── logging.rs                   日志（512 KB 轮转、panic 钩子）
    ├── storage.rs                   AppState：历史设备、声明状态、设备设置、资源解析与覆盖
    ├── presets.rs                   ProEQ / EZEQ 预设与 UI 状态存储（64 槽）
    ├── server.rs                    GitHub Releases 检查更新、版本比较
    ├── protocol/
    │   ├── eqdata.rs                8 段 EQ 数据、段包打包、biquad 系数、频响曲线、峰值增益
    │   ├── eqformat.rs              EQ 文本解析与导出（APO / GraphicEQ / Wavelet / 原生 JSON）
    │   ├── fitting.rs               多段 → 8 段拟合（岭正则最小二乘）
    │   ├── targets.rs               目标曲线加载与插值
    │   └── templates.rs             EZEQ 配置 / 模板 / 帮助文本加载
    ├── devices/
    │   ├── descriptor.rs            设备描述符表（能力 / 操作入口 / 重置模板）
    │   ├── ttk.rs                   TTGK 协议（读 / 写 / EQ 上传与生效确认）
    │   └── xuanrun.rs               旋润协议（控制传输命令）
    ├── usb/
    │   ├── base.rs                  Transport trait、DeviceEntry、TransportError
    │   ├── scanner.rs               产品表、设备枚举与合并、打开传输层、模拟设备条目
    │   ├── scan_service.rs          后台扫描线程（单飞、缓存、间隔可调、暂停 / 恢复）
    │   ├── hid_backend.rs / hid_report.rs   TTGK HID 后端与报告帧
    │   ├── usb_backend.rs           旋润 / TTGK WinUSB（libusb）后端与自动恢复
    │   └── simulator.rs             协议级模拟器（TTGK / 旋润状态机）
    └── ui/
        ├── mod.rs                   模块导出
        ├── app.rs                   eframe::App：页面栈、弹窗栈、Toast、会话 / 热插拔 / 最小化
        ├── service.rs               每会话单 IO 线程、设备命令 / 事件、后台打开与更新检查
        ├── pages/                   各页面（设备列表、TTGK、旋润、滤波器、ProEQ、EZEQ、关于）
        ├── dialogs.rs               模态弹窗（声明、内容、确认、命名、数值、预设槽位、导入、导出文本、帮助）
        ├── eq_curve.rs              ProEQ 曲线控件（网格、目标虚线、主曲线、标记、悬停读数）
        ├── share_card.rs            分享图渲染（tiny-skia + ab_glyph，960×720 PNG）
        ├── widgets.rs               共享控件（卡片、按钮、滑块、开关、圆钮、工具栏、Toast、纹理缓存）
        ├── theme.rs                 主题色与全局样式（恒定浅色）
        ├── fonts.rs                 中文字体加载与回退
        ├── rich.rs                  富文本块渲染（弹窗正文）
        └── util.rs                  数值格式化、占位符替换、频点归一化
```

---

## 九、许可与声明

- 本项目以 **MIT License** 开源，`Copyright (c) 2026 宾宾`。完整许可证文本见程序「关于 → 开源许可证 (MIT)」。
- 本项目为个人独立开发的第三方非官方工具，**与任何音频硬件品牌官方均无商业合作、授权或隶属关系**；界面与文档中提及的品牌、型号名称仅用于客观指示硬件兼容性，相关商标权与知识产权归其各自权利人所有。
- 软件按「现状」提供，不对因固件版本不匹配、误操作或异常写入导致的设备异常承担责任；请自行评估风险。
- 仓库内嵌的全部资源均为本项目**自研的中性数据与矢量绘制素材**，不含任何原厂图片、字体或专有位图。具体包括：产品表（`product-list.json`）、设备描述符表（`device-descriptors.json`）、目标曲线（`targets/*.json`）、EZEQ 配置 / 模板 / 帮助文本（`ezeq-config/`、`ezeq-template/`、`ezeq-help/`）、全部图标与设备插画（`icons/*.png`，含 `device_*.png` 设备插画、`ic_op_*.png` 操作图标、`ezeq_*.png`、`logo_yunji_launch_*.png`、`ic_back.png` 等），以及滤波器频响示意图（`icons/pic_filter_mode1..5.png`）。
- 用户仍可在 `%APPDATA%\YunjiSettings\assets-override\` 放置自己合法拥有的资源供本地加载（覆盖优先于内嵌）。
- 项目地址：<https://github.com/Binbin-miao/yunji-win>

---

## 十、对齐安卓 2.1 的界面与设备识别

相对 v1.7.6 协议基准，本版本在设备识别与界面上按安卓 2.1 的注册表、描述符模型与版式对齐。

- **设备识别表**（`assets/product-list/product-list.json` + `assets/product-list/device-descriptors.json`，共 9 款）：
  - 新增 **S03**（`13058:49685`，cb1200，描述符版本 2）；`13058:17377` 名称为 `#TEST_DEVICE#`；8 台设备改用自研中性设备插画 `icons/device_*.png`（`device_sky_sword`、`device_azure_cloud_sword`、`device_q25`、`device_s03`、`device_cloud_sword`、`device_you_got_me`、`device_yj43198pro`、`device_yj43198ultra`）。
- **能力模型与操作入口**：界面按设备描述符的能力（`capabilities`）决定设置卡显示哪些行与高级卡入口（`operationEntries`）的生成顺序——cb5100 三款具备音量、麦克风、音量平衡、高增益、LED 与 滤波器 / 金耳朵调音（EZEQ）/ 大师专业调音（ProEQ）；Q25、云中剑、S03 只有音量、麦克风与 EQ 入口（无平衡 / 增益 / LED / 滤波器），S03 另有「厂商预设」入口；旋润 3 款支持音量、平衡、增益、滤波器、LED、防插拔噪音，无麦克风与 EQ 入口。`entry_dac_eq_preset`（厂商预设）与 `entry_dac_database` 点击提示「该功能将在后续版本开放」；`component_*` 类入口不进入高级区。
- **麦克风半档读回**：描述符 `adc_volume.roundHalfDbReadbackUp=true` 的机型（凌云剑、青云剑、Q25、S03）读回值恰为 x.5 dB 时向上取整，其余机型向下取整，与安卓 2.1 行为一致。
- **ProEQ 重置模板**：S03 的「恢复出厂设置」套用其 `proEqWorkspaceResetTemplate` 八段模板（频率 20 / 180 / 500 / 2000 / 4000 / 6000 / 6500 / 16000 Hz，Q 2.2 / 0.75 / 1 / 2 / 1.6 / 6 / 3.5 / 3.5，增益 +2 / −8 / −5 / −6 / +3 / −10 / −9 / +5 dB）并把整体偏移清零；其余机型把 8 段增益与整体偏移清零，保留频率 / Q / 类型 / 名称。
- **新界面**：
  - 灰阶色板：`#F2F2F2` 页底 / 白卡 / `#1C1C1C` 主文字 / `#8A8A8A` 次级文字 / `#E0E0E0` 分割线，状态绿 `#12DD00` 仅用于连接状态圆点，错误红 `#DA3333`。
  - 设备列表：圆角卡片 + 右侧自研设备插画 + 连接状态圆点。
  - 设备页：操作行使用自研线性图标（`icons/ic_op_*.png`）与中文标题（音量增益 / 麦克风音量 / 音量平衡 / 高增益 / LED / 防插拔噪音 / 滤波器 / 金耳朵调音 / 大师专业调音 / 厂商预设 / 调音数据库）。
  - 返回按钮使用 `ic_back.png`；关于页使用自研 Logo（`icons/logo_yunji_launch_light.png`）与「版权所有 云姬®」。
  - 滤波器页补齐 5 档频响示意小图（`icons/pic_filter_mode1..5.png`）。
- **验证基线**：`cargo test --lib` 393 通过；`cargo build` / `cargo build --release` 0 警告；`YunjiSettings.exe --smoke` 75/75 通过。
