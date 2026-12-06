//! Real ACP agent against the MySQL `shop` schema from dev/docker-compose.yml.
//! Skipped unless DBIQUE_ACP_IT=1; needs network, Node (npx) and a signed-in agent CLI.
//! DBIQUE_ACP_COMMAND overrides the agent command (default: the Claude Code adapter).

use dbique_lib::ai::{self, Message, Role, acp::Agent};
use dbique_lib::db::Session;
use dbique_lib::store::{AcpAgent, Connection, Kind};

#[tokio::test]
async fn real_agent_answers_follow_ups_in_one_chat() {
    if !std::env::var("DBIQUE_ACP_IT").is_ok_and(|v| v == "1") {
        return;
    }
    let conn = Connection {
        id: String::new(),
        name: "it".into(),
        folder_id: None,
        kind: Kind::Mysql,
        host: "127.0.0.1".into(),
        port: 33306,
        username: Some("root".into()),
        database: Some("shop".into()),
        tls: false,
        srv: false,
        production: false,
        read_only: false,
        auth_database: None,
        ssh: None,
    };
    let session = Session::connect(&conn, Some("dbique")).await.unwrap();
    let schema = session.schema_summary(&conn, None).await.unwrap();
    let system = ai::system_prompt(Kind::Mysql, Some("shop"), &schema);
    let command = std::env::var("DBIQUE_ACP_COMMAND")
        .unwrap_or_else(|_| "npx -y @agentclientprotocol/claude-agent-acp".into());
    let preset = AcpAgent::from_command(&command);
    let workspace = tempfile::tempdir().unwrap();
    let agent = Agent::new(workspace.path().to_path_buf());

    let ask = "the 5 most recent orders with the customer name";
    let first = agent
        .chat(&command, preset, "", "it", &system, &[], ask, None)
        .await
        .unwrap_or_else(|e| panic!("{e}"));
    println!("{first}");
    assert!(first.contains("```sql"), "{first}");
    assert!(first.to_uppercase().contains("SELECT"), "{first}");

    // "those" only makes sense with the first turn as context.
    let history = [
        Message {
            role: Role::User,
            text: ask.into(),
        },
        Message {
            role: Role::Assistant,
            text: first.clone(),
        },
    ];
    let second = agent
        .chat(
            &command,
            preset,
            "",
            "it",
            &system,
            &history,
            "now only those that are paid",
            None,
        )
        .await
        .unwrap_or_else(|e| panic!("{e}"));
    println!("{second}");
    let upper = second.to_uppercase();
    assert!(
        upper.contains("ORDERS") && upper.contains("PAID"),
        "{second}"
    );

    // A non-query message gets a plain answer.
    let hello = agent
        .chat(
            &command, preset, "", "it", &system, &history, "thanks!", None,
        )
        .await
        .unwrap_or_else(|e| panic!("{e}"));
    println!("{hello}");
    assert!(!hello.contains("```"), "{hello}");

    // Approved runs: the agent asks for a run, then reads the result we send back.
    let ask = agent
        .chat(
            &command,
            preset,
            "",
            "it",
            &system,
            &history,
            "How many paid orders are there exactly? Run a query to find out.",
            None,
        )
        .await
        .unwrap_or_else(|e| panic!("{e}"));
    println!("{ask}");
    assert!(ask.contains("```sql run"), "{ask}");
    let query = ask
        .split("```sql run")
        .nth(1)
        .and_then(|rest| rest.split_once('\n'))
        .and_then(|(_, body)| body.split("```").next())
        .unwrap_or_else(|| panic!("no run block in {ask}"))
        .trim()
        .to_string();
    let result = session.execute(&conn, &query, None).await;
    let expected = match &result {
        Ok(r) => r.rows[0][0].to_string(),
        Err(e) => panic!("{query}: {e}"),
    };
    let mut chat = ai::Chat::default();
    chat.attach_result(ai::result_note(&query, Some("shop"), &result));
    let text = chat.turn_text("", None).unwrap();
    let answer = agent
        .chat(&command, preset, "", "it", &system, &history, &text, None)
        .await
        .unwrap_or_else(|e| panic!("{e}"));
    println!("{answer}");
    assert!(answer.contains(expected.trim_matches('"')), "{answer}");
}

/// the agent lists its models without a prompt, and a chat runs on the one picked.
#[tokio::test]
async fn real_agent_lists_models_and_chats_on_the_picked_one() {
    if !std::env::var("DBIQUE_ACP_IT").is_ok_and(|v| v == "1") {
        return;
    }
    let command = std::env::var("DBIQUE_ACP_COMMAND")
        .unwrap_or_else(|_| "npx -y @agentclientprotocol/claude-agent-acp".into());
    let preset = AcpAgent::from_command(&command);
    let workspace = tempfile::tempdir().unwrap();
    let agent = Agent::new(workspace.path().to_path_buf());

    let choice = agent
        .models(&command, preset)
        .await
        .unwrap_or_else(|e| panic!("{e}"))
        .expect("the agent reports a model option");
    println!(
        "default {} of {} models",
        choice.default,
        choice.options.len()
    );
    let other = choice
        .options
        .iter()
        .find(|o| o.value != choice.default)
        .expect("more than one model");
    let answer = agent
        .chat(
            &command,
            preset,
            &other.value,
            "models",
            "Answer in one word.\n",
            &[],
            "Say hi.",
            None,
        )
        .await
        .unwrap_or_else(|e| panic!("{} on {}: {e}", other.value, command));
    println!("{}: {answer}", other.value);
    assert!(!answer.is_empty());
    // Switching the open chat back to the agent's default is accepted too.
    agent.set_model("").await.unwrap_or_else(|e| panic!("{e}"));
}
