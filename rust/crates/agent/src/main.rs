use std::env;
use std::io::Read;

use agent::{
    api_key_from_env, Agent, AgentError, AgentOptions, ChatMessage, RequestLogger,
    DEFAULT_BASE_URL, DEFAULT_MAX_TOKENS,
};

const DEFAULT_MODEL: &str = "deepseek-chat";

fn main() {
    if let Err(error) = run() {
        eprintln!("error: {error}");
        std::process::exit(1);
    }
}

fn run() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = env::args().skip(1).collect();
    if args.iter().any(|arg| arg == "-h" || arg == "--help") {
        print_help();
        return Ok(());
    }

    let mut model = env::var("AGENT_MODEL").unwrap_or_else(|_| DEFAULT_MODEL.to_string());
    let mut base_url = env::var("AGENT_BASE_URL").unwrap_or_else(|_| DEFAULT_BASE_URL.to_string());
    let mut api_key = api_key_from_env();
    let mut log_dir = RequestLogger::default_dir();
    let mut max_tokens = env::var("AGENT_MAX_TOKENS")
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or(DEFAULT_MAX_TOKENS);
    let mut prompt_parts: Vec<String> = Vec::new();

    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--model" => model = next_value(&mut args, "--model")?,
            "--base-url" => base_url = next_value(&mut args, "--base-url")?,
            "--api-key" => api_key = Some(next_value(&mut args, "--api-key")?),
            "--log-dir" => log_dir = next_value(&mut args, "--log-dir")?.into(),
            "--max-tokens" => {
                max_tokens = next_value(&mut args, "--max-tokens")?.parse()?;
            }
            other => prompt_parts.push(other.to_string()),
        }
    }

    let api_key = api_key
        .filter(|key| !key.trim().is_empty())
        .ok_or(AgentError::MissingApiKey)?;

    let prompt = if prompt_parts.is_empty() {
        let mut buffer = String::new();
        std::io::stdin().read_to_string(&mut buffer)?;
        buffer.trim().to_string()
    } else {
        prompt_parts.join(" ")
    };
    if prompt.is_empty() {
        return Err("缺少用户输入。用法: agent [选项] \"你的请求\"".into());
    }

    let agent = Agent::new(AgentOptions {
        base_url,
        api_key,
        log_dir,
        max_tokens,
    })?;
    let completion = agent.complete(&[ChatMessage::user(prompt)], &model)?;
    println!("{}", completion.content);
    if completion.fallback_used {
        eprintln!("[note] 本次请求已自动回退为无续写引导模式");
    }
    Ok(())
}

fn next_value(
    args: &mut impl Iterator<Item = String>,
    name: &str,
) -> Result<String, Box<dyn std::error::Error>> {
    args.next()
        .ok_or_else(|| format!("{name} 缺少参数值").into())
}

fn print_help() {
    println!(
        "agent - 本地自用请求构造层\n\n\
         用法: agent [选项] [你的请求]\n\n\
         选项:\n  \
           --model <名称>      目标模型（默认 env AGENT_MODEL 或 {DEFAULT_MODEL}）\n  \
           --base-url <URL>    OpenAI 兼容接口地址（默认 env AGENT_BASE_URL）\n  \
           --api-key <KEY>     API key（默认 env AGENT_API_KEY / DEEPSEEK_API_KEY / OPENAI_API_KEY）\n  \
           --log-dir <DIR>     请求日志目录（默认 env AGENT_LOG_DIR 或 ./agent_logs/）\n  \
           --max-tokens <N>    最大输出 token（默认 env AGENT_MAX_TOKENS 或 1024）\n  \
           -h, --help          显示帮助\n\n\
         未提供请求文本时从 stdin 读取。"
    );
}
