# 云姬电脑版 · yunji-win

> **云姬 Windows 版（非官方开源移植）** —— 让云姬小尾巴 / Type-C 解码耳放在电脑上也能自由调音：8 段参数均衡器、DAC 硬件音量、麦克风增益、声道平衡、数字滤波器切换。

**关键词**：云姬电脑版 · 云姬 Windows 版 · 云姬 PC 版 · 云姬电脑端下载 · 小尾巴调音软件 · 解码耳放 EQ 工具 · TTGK · 旋润 · USB DAC 调音

🌐 **官网落地页**：<https://binbin-miao.github.io/yunji-win/> ｜ 🎛 **网页版（免安装）**：<https://binbin-miao.github.io/yunji-win/web/> ｜ ⬇ **下载**：[Releases](https://github.com/Binbin-miao/yunji-win/releases/latest)

[![License: MIT](https://img.shields.io/badge/License-MIT-blue.svg)](LICENSE)
[![Platform: Windows](https://img.shields.io/badge/Platform-Windows%2010%2F11-brightgreen.svg)]()
[![Python: 3.10+](https://img.shields.io/badge/Python-3.10%2B-blue.svg)]()
[![Rust: 2.0.0](https://img.shields.io/badge/Rust-2.0.0-orange.svg)]()

---

## 📖 项目简介

本项目为独立开发的第三方 Windows 桌面端移植版本（移植参考自官方 Android 端 v1.7.6 架构与通信协议），即社区常说的「**云姬电脑版**」。

由于市面上多数便携式解码耳放（小尾巴）仅提供了移动端 App，Windows 用户在连接电脑使用时往往无法便捷地调节 DAC 滤波模式、耳放增益档位、麦克风输入电平，更无法调用设备内置的硬件 DSP 进行专业 Parametric EQ / Easy EQ 调音。

**本项目实现了：**
- **免驱直通 (TTGK 阵营)**：利用 Windows 内置 HID 驱动，无需安装 WinUSB 或任何第三方驱动，即插即用。
- **全参数硬件 EQ 调节 (ProEQ)**：8 段双二阶 Peaking EQ 实时曲线拟合计算，一键写入硬件 DSP。
- **简易均衡器 (EZEQ)**：针对音乐与游戏场景定制特征频点与调音模板。
- **DAC 与硬件参数精细调节**：硬件音量、声道平衡、麦克风电平、高低增益、滤波器类型、LED 开关。
- **设备热插拔自动侦测**：即插即认，状态自动同步。
- **开源合规与中性设计**：本仓库完全剔除原厂商业资源与专有位图，提供自研中性数据并支持用户外部资源覆盖。

### 🦀 Rust 重写版 v2.0.0（推荐）

2027-01-01 发布的 **v2.0.0** 是本项目的 **Rust 重写版**，源码位于 [`rust/`](rust/) 目录（MIT，作者宾宾），也是目前推荐的版本：

- **纯 Rust + egui 单 exe**：界面与协议全部用 Rust 实现，产物为静态链接 CRT 的单个 `YunjiSettings.exe`，**不依赖 Python、Qt 或任何运行库**，Windows 10 / 11 解压即用。
- **对齐安卓 2.1 的机型与能力模型**：内置 9 款设备描述符（TTGK 6 款 + 旋润 3 款，含新增的 S03），界面按设备描述符能力自适应，只展示该机型真正支持的设置项。
- **全新界面**：灰阶色板、圆角设备卡与自研中性设备插画、线性操作图标；麦克风半档读回向上取整，S03 的 ProEQ 恢复出厂套用 8 段重置模板。
- **资源全部自研中性**：内嵌图标、预设与设备插画均为自研中性数据，同时支持 `%APPDATA%\YunjiSettings\assets-override\` 外部覆盖。
- **下载**：在 [Releases](https://github.com/Binbin-miao/yunji-win/releases) 下载 `YunjiSettings-v2.0.0-win64.zip`，解压后运行 `YunjiSettings/YunjiSettings.exe`。
- **旧版保留**：Python 版 **v1.7.6.2** 仍保留在仓库根目录（`app/`）与历史 Release 中，可继续使用或用于对照。

### 调音相关特性

| 功能 | 说明 |
| :--- | :--- |
| **旁通 / A-B 对比** | 一键把 EQ 置为平直以便对比原声，再按一次恢复；也可**按住空格键**临时旁通 |
| **多格式导入** | 支持 Equalizer APO、GraphicEQ、Wavelet、本工具 JSON 四种格式，可直接从 AutoEQ / squig.link 复制粘贴 |
| **自动拟合到 8 段** | 导入 10 段甚至上百点的曲线时，自动用最小二乘拟合为设备的 8 段，并给出拟合误差 |
| **增益补偿（防削波）** | 按当前曲线的峰值增益自动设置整体偏移；超出设备下限时给出明确警告 |
| **目标曲线叠加** | 内置 Harman 入耳式 2019 / 头戴式 2018 / AutoEq 中性三条参考曲线（数据来自 AutoEQ 项目），可直观对比当前调音与目标的差距 |
| **曲线悬停读数** | 鼠标在曲线上移动即显示频点、当前 EQ 值、目标值与偏差 |
| **导出分享图** | 一键导出 PNG（曲线 + 8 段参数表 + 设备名），便于社区分享 |
| **低架 / 高架滤波器** | 实验性功能，默认关闭。见下方说明 |

> ⚠️ **关于低架/高架滤波器（实验性）**
>
> 经逆向确认，官方 Android 版的 `typeList` 字段是**死数据** —— 它只参与 JSON 导入导出的字段搬运，
> 系数计算只有 peaking 一个函数，发包时硬编码写入类型 `2`。也就是说**官方从未向设备发送过峰值以外的类型**，
> 硬件是否识别低架/高架**完全未知**。
>
> 因此该功能默认关闭，需在 ProEQ 页点击「滤波器类型（实验性）」并确认风险提示后才会启用。
> 若设备实际不支持，屏幕上显示的曲线与真实听感会不一致。**请谨慎使用。**

---

## 🖼️ 界面预览

| 设备列表 | TTGK 设备主页 | 参数均衡器 (ProEQ) |
| :---: | :---: | :---: |
| ![设备列表](screenshots/01_device_list.png) | ![TTGK 主页](screenshots/04_ttgk_main.png) | ![ProEQ](screenshots/05_proeq.png) |

| 曲线悬停读数 | 简易均衡器 (EZEQ) | 关于与声明 |
| :---: | :---: | :---: |
| ![悬停读数](screenshots/06_proeq_hover.png) | ![EZEQ](screenshots/07_ezeq.png) | ![关于](screenshots/08_about.png) |

导出的分享图（曲线 + 参数表，可直接发到社区）：

![分享图](screenshots/09_share_card.png)

---

## 🎧 支持硬件

以下机型表对齐安卓 2.1，共 9 款（TTGK 阵营 6 款 + 旋润阵营 3 款）：

| 品牌 / 协议阵营 | 型号 | VID / PID | 通信方式 | 驱动要求 | 芯片 / 备注 |
| :--- | :--- | :--- | :--- | :--- | :--- |
| **TTGK** | 凌云剑 | `13058` / `17388` | USB HID 中断传输 | **Windows 原生免驱** | `cb5100` |
| **TTGK** | 青云剑 | `13058` / `17169` | USB HID 中断传输 | **Windows 原生免驱** | `cb5100` |
| **TTGK** | Q25 | `13058` / `4687` | USB HID 中断传输 | **Windows 原生免驱** | `cb1200` |
| **TTGK** | S03 | `13058` / `49685` | USB HID 中断传输 | **Windows 原生免驱** | `cb1200`，描述符版本 2（新增） |
| **TTGK** | 云中剑 | `13058` / `4678` | USB HID 中断传输 | **Windows 原生免驱** | `cb1200` |
| **TTGK** | `#TEST_DEVICE#` | `13058` / `17377` | USB HID 中断传输 | **Windows 原生免驱** | `cb5100`，测试型号 |
| **旋润** | You Got Me | `12230` / `61691` | USB 控制传输 | WinUSB / libusb | 芯片 43198 |
| **旋润** | YUNJI43198PRO | `12230` / `61692` | USB 控制传输 | WinUSB / libusb | 芯片 43198 |
| **旋润** | YUNJI43198ULTRA | `12230` / `61693` | USB 控制传输 | WinUSB / libusb | 芯片 43198 |

> **Rust 版 v2.0.0** 按安卓 2.1 的设备描述符完整支持以上 9 款，并按机型区分能力：
> - `cb5100` 的 `#TEST_DEVICE#`（测试型号）、凌云剑、青云剑：音量、麦克风、声道平衡、高增益、LED + 滤波器 / EZEQ / ProEQ；
> - Q25、S03、云中剑：只有音量、麦克风 + EZEQ / ProEQ（无声道平衡、高增益、LED 与滤波器）；S03 另有「厂商预设」入口（点击提示该功能将在后续版本开放）；
> - 旋润 3 款（43198）：音量、声道平衡、增益、滤波器、LED、防插拔噪音，无麦克风与 EQ。
>
> **旧 Python 版 v1.7.6.2** 的产品表仍为 8 款（未收录 S03），且界面未按机型能力收窄，各页签固定显示全部设置项。

**你的设备不在列表里？** 协议选择只由 VID 决定、与 PID 无关，所以同厂商的新型号通常
把 PID 加进产品表即可使用，无需改代码；安卓 2.1 起界面显示项由设备描述符的能力字段决定，新机型还可在 `assets-override/product-list/device-descriptors.json` 补充描述符 —— 见[设备适配指南](docs/设备适配.md)。

---

## 🚀 快速上手

### 方式一：下载开箱即用的 Release 版本（推荐）

前往 [GitHub Releases](https://github.com/Binbin-miao/yunji-win/releases) 页面，下载最新 Release 的 `YunjiSettings-v2.0.0-win64.zip`（Rust 重写版），解压得到 `YunjiSettings/YunjiSettings.exe` 单文件，双击即可运行 —— 无需 Python、Qt 或任何运行库。

> 旧 Python 版仍可在 `v1.7.6.2` 的 Release 下载。
> 版本号规则：Rust 重写版使用独立版本线 `v2.0.0`；旧 Python 版的主体版本对应官方安卓版版本，若仅有移植版自身修订则追加 `.N`（如 `1.7.6.1`）。

### 方式二：Rust 源码构建（需 Rust stable 工具链）

```bash
# 1. 克隆本仓库
git clone https://github.com/Binbin-miao/yunji-win.git
cd yunji-win/rust

# 2. 构建并运行
cargo build --release
target\release\YunjiSettings.exe
```

仓库 `.cargo/config.toml` 已启用 `+crt-static`，产物为静态链接 CRT 的单个可执行文件，无外部运行库依赖。

### 方式三：Python 源码运行（旧版）

要求 Python 3.10 及以上环境：

```bash
# 1. 克隆本仓库
git clone https://github.com/Binbin-miao/yunji-win.git
cd yunji-win

# 2. 安装依赖
pip install -r requirements.txt

# 3. 运行桌面端应用
python app/main.py
```

### 方式四：网页版（免安装，浏览器直连）

打开 <https://binbin-miao.github.io/yunji-win/web/>，点「连接真机」，在浏览器弹窗里选中音频设备即可 —— 不下载、不安装、不装驱动。

| 项目 | 说明 |
| :--- | :--- |
| 浏览器要求 | **桌面版** Chrome / Edge 113+（依赖 WebHID）。手机浏览器没有这个能力，页面只会显示一句「请用电脑打开」 |
| 支持机型 | TTGK 阵营 6 款（凌云剑 / 青云剑 / 云中剑 / Q25 / S03 / `#TEST_DEVICE#`）。旋润 3 款走厂商控制传输，浏览器无法发起，请用桌面版 |
| 可调功能 | 按机型能力自动显示/隐藏（Q25 / S03 / 云中剑只显示音量、麦克风、EQ 与固件）；音量 / 麦克风 / 声道平衡 / 滤波器 / 增益；8 段 EQ 曲线拖拽编辑与写入硬件；预设；四种格式导入与拟合；目标曲线对比 |
| 与桌面版的差别 | 指示灯在浏览器通道只读；旁通 / A-B 对比、导出分享图暂未移植 |
| 源码 | [`web/`](web/)（Vite + React + TypeScript），协议细节见 [`docs/web-hid-framing.md`](docs/web-hid-framing.md) |

> 刷新页面后需要重新点一次「连接真机」——浏览器每次连接都要求用户主动选择设备，这是安全限制，不是故障。

---

## 🛠️ 打包独立 EXE

当前推荐的 Rust 版直接 `cargo build --release` 即可产出单文件；以下为旧 Python 版使用 `PyInstaller` 打包为免安装的单目录/单文件程序的步骤：

```bash
pip install pyinstaller
pyinstaller --noconfirm --windowed \
    --name YunjiSettings \
    --icon app/assets/icons/app.ico \
    --add-data "app/assets;assets" \
    --collect-binaries hidapi \
    --collect-all libusb_package \
    --paths app \
    --distpath dist \
    app/main.py
```

---

## 🎨 资源覆盖机制 (Assets Override)

本开源项目已将所有图标、预设与配置完全中性化。如果高级用户拥有合法提取的原厂或自定义资源包，只需将对应文件夹放置于用户数据目录下：

```text
%APPDATA%\YunjiSettings\assets-override\
  ├── icons\
  ├── ezeq-config\
  ├── ezeq-template\
  └── product-list\
```

软件在启动与读取资源时，将自动优先加载 `assets-override\` 下的内容；若不存在则回退至开源中性资源。

---

## 📚 技术文档

- [硬件通信与 DSP 协议规范](docs/协议参考.md)：包含 TTGK 64 字节 HID 报文定义、旋润 7 字节控制传输协议、8 段 Biquad EQ 定点系数计算公式。
- [设备适配指南](docs/设备适配.md)：设备不被识别时如何查 VID/PID、如何通过资源覆盖添加新设备、什么情况需要逆向协议。

## 🧰 附带工具

```bash
python tools/list_usb_devices.py    # 列出所有 USB/HID 设备，标注是否已支持
```

当你手上有设备但软件里不显示时，用它查出 VID/PID，再按[设备适配指南](docs/设备适配.md)加进产品表。

---

## 🧪 测试

```bash
python tests/run_all.py          # 全部（单测 + GUI 冒烟）
python tests/run_all.py --unit   # 仅单元测试
python tests/run_all.py --smoke  # 仅 GUI 冒烟
```

测试**无需硬件**，全部可在离屏模式运行：

| 文件 | 覆盖内容 |
| :--- | :--- |
| `test_protocol.py` | 字节级协议往返（TTGK / 旋润） |
| `test_eq_coeffs.py` | EQ 系数数值回归（重构前后逐字节一致）、peaking/shelf 解析性质、滤波器稳定性（极点半径） |
| `test_eqformat.py` | 四种导入格式的解析与导出往返 |
| `test_fitting.py` | 任意段数 → 8 段的拟合精度（RMS 偏差） |
| `test_scan.py` | 产品表缓存、扫描合并、响应校验、HID 描述符解析、存储原子写入 |
| `smoke_gui.py` | 离屏 GUI 全流程：导航、旁通、增益补偿、四种格式导入、目标曲线、类型切换、分享图导出 |

`tests/screenshots.py` 可重新生成 README 配图。

---

## ❓ 常见问题 (FAQ)

**Q：云姬电脑版是官方软件吗？**
不是。本项目是独立开发者出于学习与跨平台便利性所做的**非官方开源移植**，与任何音频硬件品牌官方均无商业合作、赞助或授权关系，相关商标归原权利人所有。

**Q：云姬电脑版要装驱动吗？**
TTGK 阵营设备使用 Windows 原生 HID 驱动，**无需额外安装任何驱动**，插上即用；旋润阵营设备基于 USB 控制传输，若未识别可参考本文档上方的驱动说明。

**Q：云姬电脑版支持哪些设备？**
共 9 款（对齐安卓 2.1 机型表）：TTGK 阵营的**凌云剑、青云剑、云中剑、Q25、S03**（USB HID，Windows 原生免驱），旋润阵营的 **You Got Me、YUNJI43198PRO、YUNJI43198ULTRA**（USB 控制传输）；另有测试型号 `#TEST_DEVICE#`。Rust 版 v2.0.0 会按机型能力显示对应设置项。若你的设备未在列表内，欢迎在 [Issues](https://github.com/Binbin-miao/yunji-win/issues) 提交设备信息协助适配，或参考[设备适配指南](docs/设备适配.md)自行添加。

**Q：Rust 版和 Python 版有什么区别？**
Rust 版 **v2.0.0** 是单文件原生程序，不依赖 Python / Qt，启动更快，对齐安卓 2.1 的设备表（9 款）与能力模型，并采用全新界面，是目前的推荐版本；Python 版 **v1.7.6.2** 保留在仓库 `app/` 与历史 Release 中，供参考与对照。

**Q：设备列表显示「已连接」，但点进去提示「获取设备信息失败」？**
说明 libusb 能枚举到设备，但厂商控制传输没成功。现在页面会直接显示**具体原因**并提供「重试连接」按钮，可按提示处理：

| 提示中的关键词 | 含义 | 处理方式 |
| :--- | :--- | :--- |
| 句柄已失效 / 重新枚举 | 设备在通信过程中重连了 | 常见于 **USB 隔离器供电不足**。换带外部供电的隔离器，或缩短线材；也可点「重试连接」自动恢复 |
| 不支持该操作 / WinUSB | 驱动未绑定到该设备实例 | 用 Zadig 重新为该设备安装 WinUSB。**经隔离器后设备可能是新的实例，需重新确认绑定** |
| 未在超时时间内响应 | 设备无响应 | 供电不足，或隔离器不透传厂商请求 |
| I/O 错误 | 链路不稳定 | 检查线材与隔离器质量 |

也可以直接运行诊断脚本定位：

```bash
python tools/probe_xuanrun.py            # 探测所有旋润设备
python tools/probe_xuanrun.py --loop 10  # 连读 10 次测稳定性
```

它会逐层报告：能否枚举 → 描述符是否正常 → 能否 set_configuration → 控制传输是否得到响应。

**Q：换 USB 口 / 加转接头或 HUB，会不会因为设备 ID 变了而连不上？**
不会。**VID/PID 写死在设备固件里，转接不会改写它**；变化的只是 Windows 的「设备实例路径」（端口链路哈希）。
本软件只使用 VID/PID 匹配，且不持久化任何设备路径，所以换口、加 HUB、加隔离器都不影响识别 —— 这也是为什么经转接后列表仍显示「已连接」。

唯一可能受影响的是 **WinUSB 驱动绑定**：若 Zadig 按「设备实例」绑定，换口后属于新实例，旧绑定可能不适用。但那种情况的报错是「不支持该操作」，不是「句柄已失效」。

**Q：为什么加一个新设备不用改代码？**
因为协议选择只由 **VID（厂商号）** 决定，与 PID（产品号）无关 —— 可自行验证：
`grep -rn "pid" app/yunji/devices/ttgk.py app/yunji/devices/xuanrun.py` 无任何输出。
PID 仅用于在产品表里查显示名与图标。所以同厂商的新型号通常只需追加一条产品表记录。

**Q：怎么把 AutoEQ 的调音曲线导入进来？**
在 ProEQ 页点「导入」，把从 AutoEQ / squig.link 复制的内容粘进去即可。支持 Equalizer APO（`Filter 1: ON PK Fc ...`）、GraphicEQ（`GraphicEQ: 20 -3.5; ...`）、Wavelet JSON 以及本工具格式。若源配置超过 8 段，会自动拟合为设备的 8 段并显示拟合误差。

**Q：为什么导入 10 段配置后频点和原来不一样？**
设备只接受 8 段，所以程序会用最小二乘把 10 段目标曲线拟合为 8 段最接近的近似。导入后弹出的提示会给出 RMS 拟合误差，通常在 1 dB 以内。

**Q：调完 EQ 后声音变小/变闷了？**
可能是增益叠加导致削波。点「增益补偿」按钮，程序会按当前曲线的峰值增益自动设置整体偏移。注意整体偏移下限是 −8 dB，若某段增益过高会提示无法完全补偿。

**Q：旁通按钮怎么用？**
点击「旁通」把 EQ 临时置为平直，再点一次恢复。也可以**按住空格键**临时旁通、松开即恢复（焦点在按钮上时空格会触发按钮，不会误触旁通）。

**Q：为什么滤波器类型默认只有「峰值」？**
因为官方 App 从未向设备发送过其他类型（详见上文说明），硬件是否支持低架/高架未经验证。该功能需手动开启并确认风险提示。

**Q：会不会刷坏我的设备固件？**
不会。软件只会按你的操作读写设备的可配置参数（音量、EQ、滤波档位等），不会刷写固件；所有写入操作都需要你主动点击保存。

**Q：云姬电脑版和手机 App 的调音效果一致吗？**
一致。本项目复刻了设备端的 8 段双二阶滤波器计算方式（固定 96 kHz 基准采样率、Q30 定点量化），并已在真机上完成读写与提交验证，参数与手机端表现相同。

**Q：可以在 Linux / macOS 上用吗？**
目前仅在 Windows 10 / 11 上完成测试与打包：Rust 版的界面与设备通信均依赖 Windows 桌面环境，旧 Python 版则基于 Python + Qt。欢迎社区提交跨平台适配 PR。

---

## ⚠️ 免责声明 (Disclaimer)

1. 本项目为个人爱好者的开源移植与研究成果，**与「云姬」、「旋润」、「TTGK」或任何关联音频硬件制造商官方无商业合作或授权关系**。
2. 文档与界面中出现的品牌名称与设备型号仅用于客观标示硬件兼容范围，其商标与知识产权归原合法权利人所有。
3. 软件按 MIT 许可证「按现状 (AS-IS)」提供。开发者对使用本工具调节设备可能带来的任何硬件异常不承担担保责任。

---

## 📄 开源许可证

本项目基于 [MIT License](LICENSE) 开源。
