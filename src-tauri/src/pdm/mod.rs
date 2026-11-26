//! pdm 解析（M1）。
//!
//! 读 PowerDesigner 另存的 XML，规则见设计方案第 6 节。只在新建项目时解析一次。
//! 用 `quick_xml` 流式解析；遇到不认识的节点跳过并记日志，缺少 Code 的对象跳过。
//! 文件开头有 `PDM_DATA-MODEL_BIN` 的是二进制格式，直接报错提示另存为 XML。
