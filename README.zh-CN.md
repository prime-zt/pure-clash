[English](README.md) | 简体中文

<div align="center">
  <img src="assets/icons/app.svg" width="88" alt="Pure Clash 图标" />
  <h1>Pure Clash</h1>
  <p>使用 Rust 和 Zed GPUI 构建的轻量原生 Mihomo 桌面客户端</p>
  <p>
    <a href="https://linux.do" alt="LINUX DO">
      <img src="https://img.shields.io/badge/LINUX-DO-FFB003.svg?logo=data:image/svg%2bxml;base64,DQo8c3ZnIHhtbG5zPSJodHRwOi8vd3d3LnczLm9yZy8yMDAwL3N2ZyIgd2lkdGg9IjEwMCIgaGVpZ2h0PSIxMDAiPjxwYXRoIGQ9Ik00Ni44Mi0uMDU1aDYuMjVxMjMuOTY5IDIuMDYyIDM4IDIxLjQyNmM1LjI1OCA3LjY3NiA4LjIxNSAxNi4xNTYgOC44NzUgMjUuNDV2Ni4yNXEtMi4wNjQgMjMuOTY4LTIxLjQzIDM4LTExLjUxMiA3Ljg4NS0yNS40NDUgOC44NzRoLTYuMjVxLTIzLjk3LTIuMDY0LTM4LjAwNC0yMS40M1EuOTcxIDY3LjA1Ni0uMDU0IDUzLjE4di02LjQ3M0MxLjM2MiAzMC43ODEgOC41MDMgMTguMTQ4IDIxLjM3IDguODE3IDI5LjA0NyAzLjU2MiAzNy41MjcuNjA0IDQ2LjgyMS0uMDU2IiBzdHlsZT0ic3Ryb2tlOm5vbmU7ZmlsbC1ydWxlOmV2ZW5vZGQ7ZmlsbDojZWNlY2VjO2ZpbGwtb3BhY2l0eToxIi8+PHBhdGggZD0iTTQ3LjI2NiAyLjk1N3EyMi41My0uNjUgMzcuNzc3IDE1LjczOGE0OS43IDQ5LjcgMCAwIDEgNi44NjcgMTAuMTU3cS00MS45NjQuMjIyLTgzLjkzIDAgOS43NS0xOC42MTYgMzAuMDI0LTI0LjM4N2E2MSA2MSAwIDAgMSA5LjI2Mi0xLjUwOCIgc3R5bGU9InN0cm9rZTpub25lO2ZpbGwtcnVsZTpldmVub2RkO2ZpbGw6IzE5MTkxOTtmaWxsLW9wYWNpdHk6MSIvPjxwYXRoIGQ9Ik03Ljk4IDcwLjkyNmMyNy45NzctLjAzNSA1NS45NTQgMCA4My45My4xMTNRODMuNDI2IDg3LjQ3MyA2Ni4xMyA5NC4wODZxLTE4LjgxIDYuNTQ0LTM2LjgzMi0xLjg5OC0xNC4yMDMtNy4wOS0yMS4zMTctMjEuMjYyIiBzdHlsZT0ic3Ryb2tlOm5vbmU7ZmlsbC1ydWxlOmV2ZW5vZGQ7ZmlsbDojZjlhZjAwO2ZpbGwtb3BhY2l0eToxIi8+PC9zdmc+" />
    </a>
  </p>
</div>

面向 [Mihomo](https://github.com/MetaCubeX/mihomo) 的简洁、快速原生桌面客户端，用于低开销管理订阅配置、代理节点、活跃连接与实时流量。

## 界面预览

| 浅色主题 | 深色主题 |
| :---: | :---: |
| ![浅色主题概览](docs/images/overview-light.png) | ![深色主题概览](docs/images/overview-dark.png) |
| ![浅色主题托盘悬浮卡片](docs/images/tray-popover-light.png) | ![深色主题托盘悬浮卡片](docs/images/tray-popover-dark.png) |

## 功能

- **配置与订阅**：内置仅直连默认配置，支持 URL 订阅、定时自动更新、本地 YAML 导入、排序与编辑。
- **代理与测速**：按分组选择节点，实时切换规则 / 全局 / 直连模式，记住已选模式与节点，支持单节点与整组延迟测试。
- **连接与流量**：查看活跃连接的进程、目标、代理链、规则与实时流量，支持断开单条或全部连接，概览页展示实时网速。
- **系统代理与 TUN**：独立控制本机系统代理与 TUN 模式，支持选择 TUN 协议栈（`mips`、`mixed`、`system`、`gvisor`），关闭或退出时自动还原原有代理设置。
- **自定义入站监听**：在默认混合端口外添加多个 `http`、`socks`、`mixed` 端口，支持为每个监听单独设置路由模式及仅本地（`127.0.0.1`）或局域网（`0.0.0.0`）访问。
- **离线 Geo 数据库**：内置 `GeoSite.dat`、`GeoIP.dat` 和 `Country.mmdb`，开箱即用，支持在设置页一键更新。
- **应用内更新**：自动检测新版本、折叠展示各版本更新说明，支持应用内下载与一键安装。
- **桌面集成**：系统托盘（Windows 支持鼠标悬浮实时网速与模式切换卡片）、登录自启、关闭驻留托盘、单实例、深浅色主题与中英文界面。
- **轻量低占用**：原生 Rust / GPUI 客户端，不含 Mihomo 内核时内存占用通常低于 30 MB。

## 支持情况

当前正式支持并已完成实机验证的环境：**Windows 10 (x64)**、**Windows 11 (x64)** 与 **Linux GNOME (x64)**。

| 系统 / 桌面 | 支持状态 | 发行包 | 说明 |
| --- | --- | --- | --- |
| Windows 10 (x64) | ✅ 支持（已实测） | NSIS 安装包 / 便携 ZIP | 全功能支持，含托盘悬浮流量卡片 |
| Windows 11 (x64) | ✅ 支持（已实测） | NSIS 安装包 / 便携 ZIP | 全功能支持，含托盘悬浮流量卡片 |
| Linux GNOME (x64) | ✅ 支持（已实测） | `.deb` / `.rpm` / `AppImage` | 支持 Wayland / X11（已在 Fedora 44 实测）；托盘需安装 AppIndicator 扩展 |
| 其他 Linux 桌面 (x64) | 🟡 部分支持（未实测） | `.deb` / `.rpm` / `AppImage` | 已适配 Cinnamon / KDE Plasma 系统代理，欢迎反馈使用情况 |
| macOS | ❌ 暂不支持 | — | 尚未实现 |

### 平台功能对照

| 能力 | Windows 10 / 11 (x64) | Linux GNOME (x64) |
| --- | --- | --- |
| 内核、配置、代理、连接与流量 | ✅ | ✅ |
| 系统代理与 TUN 模式 | ✅ | ✅ |
| 系统托盘 | ✅ 支持悬浮流量卡片 | ✅ SNI（需 AppIndicator 扩展） |
| 登录自启与单实例 | ✅ | ✅ |
| 应用内更新 | ✅ NSIS / 便携 ZIP | ✅ AppImage / `.deb` / `.rpm` |

## 下载与安装

前往 [GitHub Releases](https://github.com/prime-zt/pure-clash/releases) 下载对应安装包。所有发行包均已内置 Mihomo 内核与离线 Geo 数据库，开箱即用。

- **Windows 安装版（`*-setup.exe`）**：当前用户安装，无需管理员权限。
- **Windows 便携版（`*-portable.zip`）**：解压到任意可写目录运行 `pure-clash.exe`，配置与数据保存在同目录中。
- **Linux（`.deb` / `.rpm`）**：使用系统包管理器安装。
- **Linux（`AppImage`）**：赋予可执行权限（`chmod +x`）后直接运行。

## 开发与贡献

源码运行需要 Rust stable 环境（直接执行 `cargo run` 即可启动）。打包方式、架构设计、安全说明与贡献规范请查看：

- [架构与安全设计文档](docs/pure-clash-architecture.md)（英文）
- [贡献指南](CONTRIBUTING.md)（英文）
- [AI 协作约定](AGENTS.md)（英文，欢迎通过 vibe coding 提交 Issue 与 PR）

## 致谢

- [Zed](https://github.com/zed-industries/zed) / GPUI：原生界面框架
- [Mihomo](https://github.com/MetaCubeX/mihomo)（MetaCubeX）：代理内核
- [Clash Verge Rev](https://github.com/clash-verge-rev/clash-verge-rev)：Linux TUN 与配置参考
- [rust-i18n](https://github.com/longbridge/rust-i18n)、[ksni](https://github.com/frostwind/ksni)、[tray-icon](https://github.com/tauri-apps/tray-icon) 及其他开源项目

## 许可证

本项目采用 [GPL-3.0](LICENSE) 许可证。

随包分发的 Mihomo 内核与 MetaCubeX 规则数据均为未经修改的上游 GPL-3.0 产物，并附带原始许可证与声明文件。Pure Clash 与 MetaCubeX 无隶属关系，也不代表上游项目的官方认可。
