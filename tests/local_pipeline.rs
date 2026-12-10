use axum::{routing::post,Json,Router};
use hive_mind::{model::{Config,Provider,Status},scheduler};
use serde_json::{json,Value};
use std::fs;
#[tokio::test]
async fn local_model_plan_execute_checkpoint(){
    async fn model(Json(body):Json<Value>)->Json<Value>{
        let prompt=body["messages"][0]["content"].as_str().unwrap_or("");
        let content=if prompt.contains("JSON array only"){
            json!([{"id":"research","agent":"researcher","objective":"Find constraints","depends_on":[]},{"id":"review","agent":"reviewer","objective":"Review constraints","depends_on":["research"]}]).to_string()
        }else{"Verified mock result".into()};
        Json(json!({"message":{"content":content}}))
    }
    let listener=tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint=format!("http://{}",listener.local_addr().unwrap());
    let server=tokio::spawn(async move{axum::serve(listener,Router::new().route("/api/chat",post(model))).await.unwrap();});
    let root=std::env::temp_dir().join(format!("hive-test-{}",uuid::Uuid::new_v4()));
    fs::create_dir_all(&root).unwrap();
    let mut c:Config=serde_json::from_str(include_str!("../examples/hive.json")).unwrap();
    c.vault=root.join("vault");fs::create_dir(&c.vault).unwrap();
    for a in c.agents.values_mut(){a.provider=Provider::Ollama{endpoint:endpoint.clone(),model:"mock".into()};}
    let mut run=scheduler::plan(&c,"team","Test the pipeline".into(),&root).await.unwrap();
    let path=root.join("run.json");
    scheduler::execute(&c,&mut run,&path,&root).await.unwrap();
    assert!(run.tasks.iter().all(|t|t.status==Status::Complete));
    assert!(path.exists());assert!(c.vault.join("Sessions").join(format!("{}.md",run.id)).exists());
    server.abort();fs::remove_dir_all(root).unwrap();
}
