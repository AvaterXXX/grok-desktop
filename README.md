<div align="center">
  <img src="assets/icon.png" width="92" height="92" alt="Grok Desktop" />
  <h1>Grok Desktop</h1>
  <p>用一个窗口管理多个 Grok CLI 会话，随时查看任务进度、上下文和用量。</p>
  <p>A community desktop client for the official Grok CLI.</p>
  <p><a href="https://github.com/AvaterXXX/grok-desktop/releases/tag/native-0.2.48-preview-20261222-152144"><b>Windows 原生预览版 0.2.48</b></a> · <a href="https://github.com/AvaterXXX/grok-desktop/releases/tag/v0.2.18">Electron 稳定版 0.2.18</a> · <a href="#english">English</a> · <a href="./CHANGELOG.md">更新日志</a></p>
</div>

## 从这里开始

Grok Desktop 适合经常在几个项目之间切换的 Grok CLI 用户。你可以让一个会话继续改代码，切到另一个会话查看结果，再回到原来的草稿。每个会话分别保留工作目录、消息队列和执行记录。

本项目由社区维护。请先在本机安装并登录官方 Grok CLI，确认终端能运行 `grok`。模型、账号权限和额度由 CLI 及相应服务提供。

| Windows x64 版本 | 如何使用 |
| --- | --- |
| [原生预览版 0.2.48](https://github.com/AvaterXXX/grok-desktop/releases/tag/native-0.2.48-preview-20261222-152144) | 下载 ZIP 和同名的 `.sha256` 文件。校验后完整解压，在解压目录运行 `grok-native.exe`。使用 Rust 和 GPUI 开发，包含五种工作区主题和新版模型菜单。 |
| [Electron 稳定版 0.2.18](https://github.com/AvaterXXX/grok-desktop/releases/tag/v0.2.18) | 下载并运行 `Grok-Desktop-0.2.18-Windows-Portable-x64.exe`。下方截图展示的是这一代界面。 |

两个客户端共用本机的 CLI 会话和部分设置。切换版本前请先退出正在运行的客户端。Windows 程序未签名，建议从本仓库的发布页下载。在下载目录中运行 `Get-FileHash .\grok-desktop-native-*.zip -Algorithm SHA256`，将目标文件的哈希与对应校验文件比较。

## 原生预览版有什么变化

- **切换模型。** 点输入框右下角的模型名打开面板，再点面板中的模型名展开列表。点选思考档位或拖动滑块，松手后生效。可以继续调整上下文，点面板外或按 Esc 收起。切换模型会更新新会话的默认模型，单独调整思考强度和上下文只影响当前会话。
- **快速模式。** 当 CLI 同时提供标准版和快速版时，点击闪电即可切换。实心闪电表示快速模式已开启。思考档位用文字和颜色区分，闪电、选中项和档位颜色会跟随主题与配色。可选档位随模型变化。
- **不同的工作区。** 经典桌面保留完整对话。暖黑调度台、回合分镜、文件审阅台和赛博朋克终端还提供回合概览，可以随时回到完整历史。
- **查看长任务。** 用 `/plan` 制订计划，或用 `/goal` 设定目标。可以同时查看目标、步骤和子代理日志。输入 `/loop` 后可在输入框上方查看并停止循环任务。可用命令以实际 CLI 会话为准。
- **撰写消息。** 可以粘贴截图、拖入文件、编辑队列。粘贴编号列表后按 Shift+Enter 继续编号，再按一次退出列表。原有条目保持原来的缩进。
- **切换上下文。** 模型同时支持两档时，新会话和未保存窗口选择的历史会话默认使用 256K。需要保留更长的对话时，可以在模型面板中选择 500K。Grok CLI 确认后，输入框右侧的圆环会平滑过渡到新的占比。悬停在圆环上或输入 `/context` 可以查看已用 token 数和当前容量。
- **从 0.2.53 升级。** 旧版可能已自动将会话保存为 500K。由于旧版没有记录是谁选择了窗口，升级后会保留原值。要缩短当前会话的上下文，请在模型面板选择 256K，或输入 `/context-window 256k`。切换到较小的窗口时，CLI 可能会压缩已有对话。
- **查看压缩进度。** 选用 256K 后，实测用量达到 230,400 个 token 时，桌面端会在会话空闲时尝试自动压缩。输入框上方会显示进度、结果和 CLI 返回的用量变化。一次粘贴大量内容仍可能超过窗口容量。切到 500K 后，桌面端不再按 256K 的门槛触发压缩。
- **查看费用。** 选择 500K 本身不会触发长上下文加价。按 [Grok Build 套餐外费率](https://docs.grok.com/build/agents-window/models-and-pricing)，Grok 4.7 单次输入超过 256K 后，普通模式从标准费率的 1 倍升至 2 倍，快速模式从 2 倍升至 3 倍。界面显示的是标价估算，实际用量和扣费以账号账单为准。

原生版仍在迁移中。系统托盘、跨屏缩放、输入法及部分 CLI 交互还需要更多实机验证。详见[迁移进度](native/PORTING_STATUS.md)和[逐页核对记录](native/PAGE_PARITY.md)。

## 日常使用

同一项目的会话可以归在一起。查找历史消息后，可以从某条消息创建分支，保留原对话继续试另一种做法。任务运行时，普通文字可以作为补充指令，带附件的消息会排队。用 `/call <会话ID> <任务>` 可以让另一个会话协作，完成后回到发起方查看结果。

<details>
<summary>查看 Electron 版截图，全部使用演示数据</summary>

![按项目管理多个会话](docs/screenshots/01-overview.png)

![查看额度、缓存命中率和速度](docs/screenshots/02-usage-and-speed.png)

![会话间协作](docs/screenshots/03-call-collaboration.png)

![深色外观](docs/screenshots/04-dark.png)

</details>

## 数据与权限

桌面端在本机读取和保存会话、草稿、附件引用与界面设置。发送消息时，Grok CLI 会根据当前配置向模型服务提交请求，请求可能包含对话上下文、文件内容和路径。用量查询、版本检查与已启用的外部工具也可能访问网络。删除本地会话只会清理本机记录。

开始处理项目之前，请检查工作目录和访问权限。公开截图或日志前，请遮盖账号、令牌、目录名和真实对话。

## 从源码构建

先克隆项目并进入根目录。

```sh
git clone https://github.com/AvaterXXX/grok-desktop.git
cd grok-desktop
```

**Windows 原生版**需要 Rust 稳定版、Visual Studio C++ 生成工具和 Git。在 PowerShell 里运行以下命令。构建脚本会为固定版本的 GPUI 应用缩放补丁，ZIP 和校验文件输出到 `native/dist/`。

```powershell
cargo fetch --manifest-path native/Cargo.toml --locked
powershell.exe -NoProfile -ExecutionPolicy Bypass -File .\native\scripts\package-native.ps1
```

**Electron 版**使用 Node.js 22.12 或更高版本。

```sh
npm ci
npm start
```

Windows 便携版用 `npm run dist:win` 构建。目录版可依次运行 `npm run dist:win:dir` 和 `npm run install:win:local`。Linux 和 macOS 可查看 `package.json` 中的构建脚本。运行 `npm run shots` 可以从虚构数据生成演示截图。

---

## English

Grok Desktop brings multiple Grok CLI sessions into a single window. Each session keeps its own draft, queue and work history. You can switch projects while a task runs, follow plan steps and subagents, branch from a message and check context usage.

Install the official Grok CLI and sign in first. Confirm that `grok` works in a terminal. This community project is independent of xAI.

- **[Windows x64 native preview 0.2.48](https://github.com/AvaterXXX/grok-desktop/releases/tag/native-0.2.48-preview-20261222-152144)** — Download the ZIP and its SHA-256 file, compare the checksum, extract the complete folder and run `grok-native.exe`. The preview includes five workspaces. Click the model name to adjust reasoning and context without reopening the menu. Use the lightning button when the CLI offers a matching Fast variant. Some Windows integrations are still being tested.
- **[Windows x64 Electron stable 0.2.18](https://github.com/AvaterXXX/grok-desktop/releases/tag/v0.2.18)** — Run the portable EXE. The [sample screenshot](docs/screenshots/01-overview.png) shows Electron with fictional data.

The Windows downloads are unsigned. Quit the running client before switching versions because both clients share local session files. The desktop app stores session data and preferences locally. The CLI sends requests to the configured service, which may include project context and file contents. Usage queries, update checks and connected tools may also access the network.

For source builds, follow the [commands above](#从源码构建). The native package requires Windows, a stable Rust toolchain, Git and Visual Studio C++ Build Tools. Electron uses Node.js 22.12 or newer.

## License

[MIT](LICENSE). Grok, xAI and the official CLI belong to their respective owners.
