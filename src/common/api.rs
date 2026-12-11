use anyhow::{bail,Context,Result};
use serde_json::Value;

/// An error reply from the Hive-Mind server, keeping the server's error code.
#[derive(Debug)]
pub struct Failure { pub code:Option<String>, pub message:String }
impl std::fmt::Display for Failure {
    fn fmt(&self,f:&mut std::fmt::Formatter<'_>)->std::fmt::Result{
        match &self.code{Some(code)=>write!(f,"{code}: {}",self.message),None=>f.write_str(&self.message)}
    }
}
impl std::error::Error for Failure {}

#[derive(Clone)]
pub struct Client { endpoint:String, token:String, http:reqwest::Client }
impl Client {
    pub fn new(endpoint:&str,token:&str)->Result<Self>{
        let url=reqwest::Url::parse(endpoint)?;
        if !url.username().is_empty()||url.password().is_some()||url.query().is_some()||url.fragment().is_some(){bail!("Invalid API base URL");}
        if url.scheme()!="https" && !(url.scheme()=="http"&&matches!(url.host_str(),Some("127.0.0.1"|"localhost"|"[::1]"))){bail!("Remote API connections require HTTPS");}
        if token.len()<24{bail!("API token must be at least 24 characters");}
        Ok(Self{endpoint:endpoint.trim_end_matches('/').into(),token:token.into(),http:reqwest::Client::builder().redirect(reqwest::redirect::Policy::none()).timeout(std::time::Duration::from_secs(3600)).build()?})
    }
    pub async fn request(&self,method:reqwest::Method,path:&str,body:Option<Value>)->Result<Value>{
        let mut request=self.http.request(method,format!("{}{}",self.endpoint,path)).bearer_auth(&self.token);
        if let Some(body)=body{request=request.json(&body);}
        let response=request.send().await.context("Cannot connect to Hive Mind API")?;
        let status=response.status();
        let value:Value=response.json().await.context("Invalid server response")?;
        if !status.is_success(){
            let code=value["code"].as_str().map(str::to_owned);
            let message=value["error"].as_str().map(str::to_owned).unwrap_or_else(||format!("{status}: {value}"));
            return Err(Failure{code,message}.into());
        }
        Ok(value)
    }
}
