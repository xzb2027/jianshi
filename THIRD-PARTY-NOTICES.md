# 第三方组件与许可说明

简示以 MIT 许可发布，版权归原作者 HaujetZhao 所有，详见 `LICENSE`。

本项目基于 [HaujetZhao/IME-Indicator](https://github.com/HaujetZhao/IME-Indicator) 精简重构，保留原 MIT 许可与版权声明；上游日韩语言支持、鼠标跟随、自动切换等功能已移除。

## Rust 依赖

| 组件 | 版本 | 许可 | 用途 |
| --- | --- | --- | --- |
| windows | 0.58 | MIT OR Apache-2.0 | Win32 / GDI+ / 原生控件绑定 |
| serde | 1.0 | MIT OR Apache-2.0 | 配置序列化 |
| toml | 0.8 | MIT OR Apache-2.0 | 读取 `config.toml` |
| log | 0.4 | MIT OR Apache-2.0 | 轻量日志 |
| embed-resource（构建期） | 1.4 | MIT | 将图标资源编入 exe |

完整依赖树与版本以 `rust_indicator/Cargo.lock` 为准。
