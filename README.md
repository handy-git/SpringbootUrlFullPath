# SpringbootUrlFullPath

在 Java/Kotlin 的 Spring 映射注解上显示完整 URL，点击复制，并支持生成 `curl`、选择方法或方法体、高亮代码块、调整工具窗口和空编辑区自动打开 README。

## 分支

- `main`：IntelliJ IDEA `2026.2` 插件，ID `com.adgainai.springbooturlfullpath`，版本 `3.0.1`，产物 `SpringbootUrlFullPath-3.0.1.zip`
- `openidea`：OpenIDEA WASM 插件，ID `handy.springbooturlfullpath`，版本 `0.1.0`，API `^1.24`，产物 `handy.springbooturlfullpath-0.1.0.oiplugin`

统一 Release 工作流会同时构建两个分支。`openidea` 分支只保留 OpenIDEA 插件源码。

## 安装

从 [Releases](https://github.com/handy-git/SpringbootUrlFullPath/releases) 下载对应包，在 IDE 的 `Settings → Plugins` 中从本地文件安装。OpenIDEA 正式包由 `handy` 签名。

## 构建

`main` 需要 JDK `25`、IntelliJ IDEA `2026.2`：

```bash
./gradlew buildPlugin
```

OpenIDEA 分支说明见 [`openidea` README](https://github.com/handy-git/SpringbootUrlFullPath/blob/openidea/README.md)。

## 许可证

本项目采用 [Apache License 2.0](LICENSE)。
