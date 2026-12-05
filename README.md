# WeixinMultiAccount

微信多开 · Windows 桌面端的微信 4.x 多账号管理器。使用 Tauri 2 + Rust 构建，界面为原生 WebView2 前端，账号、配置和日志全部保存在本机。

> 非官方项目，与腾讯公司无关。使用前请遵守微信软件许可和相关平台规则。

## 功能

- **微信 4.x 环境探测**：自动识别 `Weixin.exe`、`xwechat_files` 数据目录和 `Weixin.dll` 版本资源目录，并持续检查路径是否可用。
- **账号管理**：扫描本地账号目录和共存程序，按微信号合并展示；支持头像、昵称、备注、搜索、隐藏和删除。
- **多账号启动**：双击卡片启动或切换窗口；支持复选框、空白处拖拽框选，以及「启动全部 / 启动选中 (N)」。
- **共存账号**：为每个账号创建独立的 `Weixi?.exe` 和配套资源，多个账号可同时登录、互不影响。
- **补丁管理**：按微信版本扫描防撤回等渠道，显示适配状态并支持开关；写入前保留 `.bak` 备份。
- **运行日志**：在应用内查看最近的运行日志，快速定位路径、进程和补丁问题。
- **本地优先**：不依赖云端配置，不上传账号数据；主题、路径和账号备注均保存在本机 JSON 文件中。

## 界面

### 账号管理

![账号管理](docs/screenshot-accounts.png)

> 截图中的账号、wxid 和本地路径均为演示数据，本地路径已替换为通用路径；界面文案以当前版本为准。

支持复选框选中和空白处拖拽框选：

![账号选中](docs/screenshot-accounts-selected.png)

![框选账号](docs/screenshot-accounts-marquee.png)

### 工作台

![工作台](docs/screenshot-home.png)

### 实用工具

![实用工具](docs/screenshot-tools.png)

## 环境要求

- Windows 10 / 11 x64
- 已安装微信 4.x
- Rust 1.77+
- Node.js 18+（仅用于安装 Tauri CLI 和打包）
- WebView2 Runtime（Windows 10/11 通常已自带）

## 构建与运行

```powershell
# 安装前端依赖（主要是 Tauri CLI）
npm install

# 开发模式运行
npm run dev

# 构建发布版和 NSIS 安装包
npm run build
```

也可以直接编译 Rust 后端：

```powershell
cd src-tauri
cargo build
```

开发版可执行文件位于 `src-tauri/target/debug/weixin-multi-account.exe`，发布版和安装包位于 `src-tauri/target/release/`。

运行测试：

```powershell
cd src-tauri
cargo test
```

## 项目结构

```text
WeixinMultiAccount/
├─ src/                         前端静态页面
│  ├─ index.html                应用外壳、导航和页面容器
│  ├─ js/
│  │  ├─ app.js                 启动、路由、主题、轮询
│  │  ├─ bridge.js              Tauri invoke 封装和通用 UI 工具
│  │  └─ views/                 工作台、账号、工具、日志、设置
│  └─ styles/                   主题变量和页面样式
├─ src-tauri/
│  ├─ assets/weixin.json        微信 4.x 能力档案（路径、互斥体、补丁规则）
│  ├─ src/
│  │  ├─ lib.rs                 Tauri 应用入口
│  │  ├─ commands.rs            前端命令层
│  │  ├─ account.rs             账号扫描、登录、共存
│  │  ├─ config.rs              配置目录和 JSON 读写
│  │  ├─ profile.rs             昵称、头像、进程映射
│  │  ├─ weixin.rs              微信档案和路径探测
│  │  ├─ patch/                 特征码、PE、规则、缓存、补丁服务
│  │  └─ win/                   进程、窗口、句柄、注册表、版本
│  ├─ Cargo.toml
│  └─ tauri.conf.json
├─ docs/                        界面截图
├─ package.json
└─ README.md
```

## 配置与数据

默认目录：

```text
%APPDATA%\WeixinMultiAccount\UserFiles\
├─ LocalGlobalConfig.json   主题、列设置等界面偏好
├─ LocalSwConfig.json       微信三处路径、登录窗尺寸、渠道开关
├─ SwAccData.json           账号备注、隐藏状态、绑定信息
├─ SwCache.json             补丁适配缓存
└─ logs\                    运行日志
```

说明：

- `pid`、窗口句柄等运行态只保存在内存中，应用退出后失效。
- 删除账号只从列表移除并清理对应的共存程序，不会删除微信聊天数据。
- 账号数据和配置文件可能包含微信号、路径等信息，提交代码或截图前请先脱敏。

## 实现说明

1. **路径探测**：按「已保存路径 → 注册表 → 运行中的微信进程 → 常见安装位置」依次查找，三项路径分别校验。
2. **账号识别**：本地账号来自 `xwechat_files` 下的账号目录；共存账号来自安装目录下的 `Weixi?.exe`；同一个微信号的原生数据和共存实例会合并为一个卡片。
3. **共存创建**：复制主程序和版本资源，改写程序序号及互斥体名称，生成独立运行实例。
4. **启动与切换**：启动前处理微信的单实例互斥体句柄，登录窗口按设置的尺寸铺成网格；已运行账号双击切换窗口。
5. **补丁开关**：按完整 4 段微信版本（如 `4.1.6.40`）匹配特征码，识别文件当前状态；写入前备份，关闭时恢复原始字节。微信升级后启动时会自动按新版本重新扫描，旧版本缓存自动清理。

## 已知限制

- 仅支持 Windows，且只面向微信 4.x；微信大版本更新可能暂时没有对应特征码，此时会显示「待软件更新」，无需重装微信。
- 共存账号会复制一份程序资源，创建数量越多，占用的磁盘空间越大。
- 某些路径、进程或补丁操作可能需要管理员权限；权限不足时会在日志和界面中提示。
- 工具涉及对本地微信程序文件的读写，使用前请自行备份重要数据，并遵守相关软件许可和平台规则。

## 常见问题

**没有识别到微信 4.x？**  
到「设置」检查主程序、数据目录和版本资源目录，或点击「重新探测路径」。

**补丁显示「待软件更新」？**  
说明当前微信版本还没有对应的特征码。不需要重装微信，等软件更新适配即可；微信升级到已有规则的版本时，软件会自动重新扫描并适配，旧版本缓存会清理。

**新建账号后磁盘占用变大？**  
共存账号会复制 `Weixin.exe` 和 `Weixin.dll` 等资源，这是正常现象；不需要的账号可在卡片菜单中删除共存程序。

**删除账号会删除聊天记录吗？**  
不会。删除只清理列表记录和对应的共存程序，微信自己的聊天数据仍保留在原数据目录。

**启动失败或窗口没有出现？**  
确认微信路径正确、没有残留的微信进程，并尝试以管理员身份运行；具体原因可到「运行日志」查看。

## 许可证

本项目使用 MIT License，详见 [`LICENSE`](LICENSE)。

`src-tauri/assets/weixin.json` 中的部分微信适配规则标注了第三方作者，公开分发前请先确认授权并保留署名，详见 [`THIRD_PARTY_NOTICES.md`](THIRD_PARTY_NOTICES.md)。
