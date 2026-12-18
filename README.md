# SpringbootUrlFullPath

本分支仅提供 SpringbootUrlFullPath 的 OpenIDEA 插件实现。

## 功能

- **Mapping URL**：在 Java/Kotlin 的 `@GetMapping`、`@PostMapping`、`@PutMapping`、`@DeleteMapping`、`@PatchMapping`、`@RequestMapping` 上显示完整路径 Code Lens；支持类级与方法级路径笛卡尔积、`path`/`value` 数组、`prefix`，点击后按换行复制全部路径。
- **Generate curl**：点击方法映射左侧图标，生成并复制 `curl`；支持 HTTP 方法推断、路径变量、查询参数、`@RequestBody`、自定义请求体包装注解、DTO 字段、`@JsonProperty`、继承字段及端口推断。
- **方法选区**：编辑器右键可选中完整方法、包含 `{}` 的方法体、不包含 `{}` 的方法体内容。
- **当前代码块提示**：开启设置后，光标停在 `{}` 代码块内时高亮块内编辑行；关闭设置后清除高亮。
- **空编辑区自动 README**：开启设置且当前窗口没有打开文件时，打开或创建项目根目录 `README.md`。
- **工具窗口调整**：编辑器右键提供 `resizeLeft`、`resizeRight`、`resizeUp`、`resizeDown`，`Alt+H` 绑定左调整。

## 环境与安装

- 插件 ID：`handy.springbooturlfullpath`
- 发布者：`handy`
- 目标版本：本机 OpenIDEA `0.1.61`，插件 API `^1.24`。
- Rust 最低版本：`1.88`（代码使用 edition 2024 与 let-chain）。
- 项目根目录即插件目录。已安装 OpenIDEA 插件 CLI 后，在仓库根目录执行：

```bash
openidea-plugin build
openidea-plugin link
```

`main` 分支的统一 Release 工作流会同时构建本分支的 `.oiplugin`；`openidea-v*` 标签发布的正式包由发布者 `handy` 签名。可以从 GitHub Releases 下载后，通过 OpenIDEA 的 `Settings › Plugins › Install Plugin from Package File…` 安装。未签名的预发布包安装时，OpenIDEA 会显示未签名提示。

## 插件能力

- 必需：`project.read`、`editor.read`、`clipboard`、`events`。
- 可选：`project.write`（创建缺失的 `README.md`）、`ide.commands`（调用 OpenIDEA 内置工具窗口调整命令）。
- 未授予 `project.write` 时，已有的 `README.md` 仍可打开；自动创建会提示授权失败。
- 未授予 `ide.commands` 时，窗口调整命令不可用，其他功能不受影响。

## 设置项

- `prefix`：拼接在 Mapping URL 前，默认为空；支持如 `http://localhost:8080/api` 的基址，并自动合并尾随斜杠。
- `wrapperMappings`：将方法参数注解映射为请求体包装字段名，并将 DTO 字段注解映射为 JSON 键，默认包含 `XXX -> _body`、`Biz -> bizData`。
- `gutterHighlightCurrentBlock`：开启后在光标进入代码块时高亮块内编辑行，默认关闭。
- `autoFile`：开启后在空编辑区打开/创建根目录 `README.md`，默认关闭。

## 端口推断顺序

`curl` 端口按以下顺序近似推断：

1. `.idea/runConfigurations`、`.run`、`.idea/workspace.xml`、`.openidea` 中的 `--server.port`、`-Dserver.port` 或 `SERVER_PORT`。
2. 活动 profile 对应的 `application-{profile}.properties/yml/yaml`，再回退到默认 `application.*`。
3. 默认端口 `8080`。

## 与 IntelliJ 版的差异

- OpenIDEA 版使用轻量 Java/Kotlin 词法与结构扫描，不依赖 IntelliJ PSI；Mapping 注解按短名匹配，不校验 Spring 完整包路径。常见 Controller、DTO 与注解写法可用，但不解析常量路径、字符串拼接、Kotlin 表达式体/无花括号方法、完整泛型、独立 getter/setter 上的注解及完整父类类型。
- OpenIDEA 的编辑区装饰无法只给 gutter 着色，因此“当前代码块”改为高亮块内代码行。
- OpenIDEA 内置窗口调整命令的步长为 24px，且依赖内置命令在当前上下文可用；原 IntelliJ 动作使用 100px。
- OpenIDEA 在无窗口的 `on-startup-finished` 激活中无法打开编辑器，因此空编辑区自动 README 通过带窗口上下文的空编辑区聚焦、关闭文件或开启 `autoFile` 设置时检查；若首次启动时宿主未发送相关事件，将在下一次空编辑区聚焦、关闭文件或开启设置时触发。
- 同一项目多窗口在 600ms 内同时关闭文件时，自动 README 定时检查可能被合并到其中一个窗口，因为 OpenIDEA 的调用上下文不提供窗口 ID。
- 多项目存在同名 DTO 时按当前文件包名、导入与索引结果近似匹配；运行配置按项目文件读取，不等同于 IntelliJ `RunManager`。
- Code Lens、Gutter 与光标停止事件都会重新扫描当前文档；超大文件可能出现可感知延迟。

## 许可证

本项目采用 [Apache License 2.0](LICENSE)。
