# FuckXuexitongPro

> **把网课丢给它，你去吃点好的。**

超星学习通刷课助手：图形界面客户端，免 Python、免浏览器、双击即用。
纯 HTTP 协议实现，关掉窗口也能在托盘里安静刷课。
界面简洁，主色调为学习通红。

## 为什么做它

市面上学习通刷课工具几乎都是命令行脚本：要装 Python、配依赖、改配置文件，
对不熟悉技术的同学太不友好。FuckXuexitongPro 把「登录、选课、开刷、防误关」
全部装进一个图形界面里：

| | 终端脚本 | 浏览器挂机 | **FuckXuexitongPro** |
| --- | --- | --- | --- |
| 运行方式 | 命令行 + ini 配置 | 开浏览器挂网页 | **双击即用的客户端** |
| 依赖 | Python 3.13 + 一堆包 | 浏览器 + 插件 | **无任何依赖** |
| 登录 | 改配置文件填账密 | 网页里手动操作 | **窗口内扫码 / 账密 / 浏览器** |
| 进度 | 终端进度条 | 看网页 | **实时进度条 + 日志** |
| 后台运行 | 终端挂着 | 依赖浏览器存活 | **托盘后台，关窗继续刷** |
| 配置 | 手改 config.ini | 手动设浏览器路径 | **默认即最优，零配置** |

## 功能特性

- ✅ 扫码登录（学习通 APP 扫一扫）/ 账号密码登录 / 内嵌浏览器登录（Windows）
- ✅ 登录态持久化，短时间内打开程序免重复登录
- ✅ 视频 / 音频任务点自动模拟播放 + 心跳上报（随机 30~90 秒一报，模拟真实观看）
- ✅ 文档 / 阅读任务点自动完成
- ✅ 默认平台最高倍速 2.0x，可调 1.0 ~ 2.0
- ✅ 章节测验（作业）与直播任务自动跳过——不作答，避免乱答影响成绩
- ✅ 实时进度条 + 运行日志（`0:01:00 / 0:10:27（9.6%）`，每秒刷新）
- ✅ 关闭窗口最小化到托盘，后台继续刷课；托盘右键退出
- ✅ 单课程时限 / 完成阈值可调；账号触发风控时分步恢复引导
- ✅ 深色模式 / 简繁英三语

## 下载安装

到 [Releases](https://github.com/declanhe/FuckXuexitongPro/releases) 页面下载：

| 平台 | 文件 | 说明 |
| --- | --- | --- |
| Windows | `FuckXuexitongPro-vX.Y.Z-portable.zip` | 免安装，解压即用 |
| Windows | `FuckXuexitongPro_X.Y.Z_x64-setup.exe` | 安装版 |
| macOS | `FuckXuexitongPro_X.Y.Z_universal.dmg` | 同时支持 Apple Silicon 和 Intel 芯片 |

- **Windows 10（较新版本）/ Windows 11**：双击即用，无需安装任何依赖
- **macOS**：未签名应用，首次打开请右键 → 打开；登录请用扫码（"浏览器登录"仅 Windows 提供）
- 如果 Windows 弹出"已保护你的电脑"：点"更多信息" → "仍要运行"（程序未购买数字签名）
- 用 QQ / 微信传文件请先打包压缩，直接发 exe 可能被拦截或改名

## 使用方法

1. 双击启动
2. 用**学习通 APP** 扫窗口里的二维码（推荐），或切换到账号密码 / 浏览器登录
3. 在"我的课程"勾选要刷的课程 → 点"开始刷课"
4. 在"刷课进度"页实时查看每门课的章节、视频进度条和日志
5. 想去干别的？直接关窗口，程序缩到屏幕右下角托盘继续刷；
   托盘左键点图标恢复窗口，右键菜单退出

> ⚠️ 账密登录输的是**学习通账号**（通常是手机号），不是学校统一认证平台的密码。
> 如果账号在非常用设备登录需要短信验证：先用浏览器登录一次学习通网页版，之后再用本工具。

## 倍速与账号安全

- 默认"平台最高"（2.0x）就是学习通允许的上限，无需任何设置
- 倍速越高刷得越快，被风控盯上的概率也越大；请自行权衡
- 如果提示"账号被临时限制"：软件会弹出提示框，跟着里面的四个步骤
  （等待冷却 → 网页版人工验证 → 重新登录 → 先只挂一门课）即可恢复

## 从源码构建

```bash
# 环境：Node 18+、Rust stable、VS Build Tools（Windows）/ Xcode（macOS）
npm install            # 安装前端依赖（建议 npmmirror）
npm run tauri dev      # 开发调试
npm run tauri build    # 构建产物（src-tauri/target/release/bundle/）
```

- 换应用图标：`node scripts/make-icon.mjs && npx tauri icon app-icon.png`
- macOS 无法在 Windows 上交叉编译：打 `v*` 标签推送后，CI 会自动
  构建双平台产物并发布到 Releases
- 重新打便携 zip：`release/pack.ps1`（Windows）

### 项目结构

```
src-tauri/src/
├── core/                 # 核心引擎（纯 HTTP 协议实现）
│   ├── crypto.rs         # 登录 AES-CBC / 心跳 enc 的 MD5
│   ├── cookies.rs        # 可导出的 Cookie 存储（等价 requests.Session）
│   ├── session.rs        # HTTP 会话与统一请求封装
│   ├── login.rs          # 账密登录（fanyalogin）+ 扫码登录协议
│   ├── decode.rs         # 课程列表 / 章节树 / 任务卡片 mArg 解析
│   ├── courses.rs        # 课程列表（courselistdata + 文件夹遍历）
│   ├── runner.rs         # 单课程执行器（视频模拟 / 心跳 / 文档 / 阅读）
│   ├── engine.rs         # 任务调度：启动 / 停止 / 事件转发
│   ├── events.rs         # 进度事件 + 停止令牌
│   └── browser_login.rs  # WebView2 浏览器登录（Windows）
├── commands.rs           # Tauri 命令层（前端 invoke 的接口）
├── config.rs             # 配置持久化（倍速 / 阈值 / 时限）
└── lib.rs                # 应用入口（托盘 / 关窗后台）

src/                      # 前端（Vue 3 + TS）
├── api.ts                # invoke 封装
├── App.vue               # 登录态路由
└── components/
    ├── Login.vue         # 扫码 / 账密 / 浏览器登录
    └── Home.vue          # 课程列表 / 刷课进度 / 设置
```

### 技术要点

- 协议与官方网页客户端一致：fanyalogin AES-CBC 加密、心跳 enc MD5（盐
  `d_yHJ!$pdA~5`）、mArg 任务卡片解析；扫码协议逆向自 passport2 登录页脚本并实测
- 模拟真实观看：随机 30~90 秒心跳间隔、随机收尾延时，403 风控自动刷新会话重试
- 全异步（tokio）：课程串行队列（一次一门，防风控），暂停/停止秒级响应
- Windows 上的"浏览器登录"通过 WebView2 CookieManager 复用网页登录会话

## 免责声明

本项目仅供学习交流使用，请尊重学习本身——工具只是帮你把重复劳动省下来，
该学的东西还是要学的。使用本工具产生的一切后果由使用者自行承担。
