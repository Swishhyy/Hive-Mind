//! Isolated development worktrees. Never merge or push automatically.
use anyhow::{bail,Context,Result};
use std::{path::{Path,PathBuf},process::Command,fs};

fn git(cwd:&Path,args:&[&str])->Result<String>{
    let output=Command::new("git").current_dir(cwd).args(args).output().context("Git executable unavailable")?;
    if !output.status.success(){bail!("Git operation failed: {}",String::from_utf8_lossy(&output.stderr));}
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_owned())
}
pub fn prepare(root:&Path,run:&str,task:&str)->Result<PathBuf>{
    uuid::Uuid::parse_str(run).context("Invalid run ID")?;
    if task.is_empty()||!task.chars().all(|c|c.is_ascii_alphanumeric()||c=='-'||c=='_'){bail!("Invalid task ID");}
    let top=PathBuf::from(git(root,&["rev-parse","--show-toplevel"])?).canonicalize()?;
    if top!=root.canonicalize()?{bail!("Project root must be a Git repository root");}
    let base=root.join(".hive/worktrees").join(run);
    fs::create_dir_all(&base)?;
    let directory=base.join(task);
    let branch=format!("hive/{run}/{task}");
    if directory.exists(){
        let actual=git(&directory,&["branch","--show-current"])?;
        if actual!=branch{bail!("Existing worktree branch mismatch");}
        return Ok(plain(directory.canonicalize()?));
    }
    let path=directory.to_str().context("Worktree path is not valid UTF-8")?;
    git(root,&["worktree","add","-b",&branch,path,"HEAD"])?;
    Ok(plain(directory.canonicalize()?))
}
/// A worker's checkout and what would be lost with it.
#[derive(serde::Serialize)]
pub struct Checkout {
    pub run: String,
    pub task: String,
    pub path: String,
    /// Files with changes that are not committed there.
    pub files: Vec<String>,
    /// Commits on its branch that the project's branch does not have.
    pub commits: usize,
}

fn inspect(root:&Path,run:&str,task:&str)->Result<Checkout>{
    uuid::Uuid::parse_str(run).context("Invalid run ID")?;
    if task.is_empty()||!task.chars().all(|c|c.is_ascii_alphanumeric()||c=='-'||c=='_'){bail!("Invalid task ID");}
    let directory=root.join(".hive/worktrees").join(run).join(task);
    let branch=format!("hive/{run}/{task}");
    // A folder without its own `.git` would answer for the project instead.
    if !directory.join(".git").is_file()||git(&directory,&["branch","--show-current"])?!=branch{
        bail!("That is not one of Hive Mind's checkouts");
    }
    // Ignored files count: removing a checkout deletes them too.
    let files=git(&directory,&["status","--porcelain","--untracked-files=all","--ignored=matching"])?.lines()
        .filter_map(|line|line.trim_start().split_once(' ').map(|(_,name)|name.trim().to_owned())).collect();
    let commits=git(root,&["rev-list","--count",&format!("HEAD..{branch}")])?.parse()?;
    Ok(Checkout{run:run.into(),task:task.into(),path:plain(directory).display().to_string(),files,commits})
}

/// Every checkout Hive Mind left under this project.
pub fn list(root:&Path)->Result<Vec<Checkout>>{
    let mut found=Vec::new();
    let Ok(runs)=fs::read_dir(root.join(".hive/worktrees")) else{return Ok(found)};
    for run in runs.flatten(){
        for task in fs::read_dir(run.path()).into_iter().flatten().flatten(){
            let (run,task)=(run.file_name(),task.file_name());
            let (Some(run),Some(task))=(run.to_str(),task.to_str()) else{continue};
            if let Ok(checkout)=inspect(root,run,task){found.push(checkout);}
        }
    }
    found.sort_by(|a,b|(&a.run,&a.task).cmp(&(&b.run,&b.task)));
    Ok(found)
}

/// Removes a checkout and its branch. Work that exists only there needs `discard`.
pub fn remove(root:&Path,run:&str,task:&str,discard:bool)->Result<()>{
    let checkout=inspect(root,run,task)?;
    if !discard&&(!checkout.files.is_empty()||checkout.commits>0){
        bail!("That checkout holds work found nowhere else, so it was kept");
    }
    let mut args=vec!["worktree","remove"];
    if discard{args.push("--force");}
    args.push(&checkout.path);
    git(root,&args)?;
    git(root,&["branch","-D",&format!("hive/{run}/{task}")])?;
    let _=fs::remove_dir(root.join(".hive/worktrees").join(run));
    Ok(())
}

/// Windows' `\\?\` form of a path, which `cmd.exe` cannot start in, written the ordinary way.
pub(super) fn plain(path:PathBuf)->PathBuf{
    match path.to_str().and_then(|text|text.strip_prefix(r"\\?\")){
        Some(rest) if !rest.starts_with(r"UNC\")=>PathBuf::from(rest),
        _=>path,
    }
}

#[cfg(test)]
mod tests{
    use super::*;
    #[test]
    fn isolates_worktree_changes(){
        if Command::new("git").arg("--version").output().is_err(){return;}
        let root=std::env::temp_dir().join(format!("hive-worktree-{}",uuid::Uuid::new_v4()));
        fs::create_dir_all(&root).unwrap();
        git(&root,&["init"]).unwrap();
        git(&root,&["-c","user.name=Hive Test","-c","user.email=test@example.invalid","-c","commit.gpgsign=false","commit","--allow-empty","-m","initial"]).unwrap();
        let run=uuid::Uuid::new_v4().to_string();
        let a=prepare(&root,&run,"worker-a").unwrap();
        let b=prepare(&root,&run,"worker-b").unwrap();
        fs::write(a.join("one.txt"),"a").unwrap();
        assert!(!b.join("one.txt").exists());assert!(!root.join("one.txt").exists());
        assert_eq!(prepare(&root,&run,"worker-a").unwrap(),a);
        assert!(!a.to_str().unwrap().starts_with(r"\\?\"));
        let kept=list(&root).unwrap();
        assert_eq!(kept.iter().map(|c|(c.task.as_str(),c.files.len())).collect::<Vec<_>>(),[("worker-a",1),("worker-b",0)]);
        assert!(remove(&root,&run,"worker-a",false).is_err()&&a.join("one.txt").exists(),"unsaved work stays");
        assert!(remove(&root,&run,"..",true).is_err()&&remove(&root,"../x","worker-a",true).is_err());
        fs::write(b.join(".gitignore"),"*.env\nout/").unwrap();fs::write(b.join("keys.env"),"k").unwrap();
        fs::create_dir(b.join("out")).unwrap();
        for name in ["1","2","3"]{fs::write(b.join("out").join(name),"x").unwrap();}
        let mut files=list(&root).unwrap().remove(1).files;files.sort();
        assert_eq!(files,[".gitignore","keys.env","out/"]);
        fs::remove_file(b.join(".gitignore")).unwrap();fs::remove_file(b.join("keys.env")).unwrap();
        fs::remove_dir_all(b.join("out")).unwrap();
        remove(&root,&run,"worker-b",false).unwrap();
        remove(&root,&run,"worker-a",true).unwrap();
        assert!(!a.exists()&&!b.exists()&&list(&root).unwrap().is_empty());
        assert!(git(&root,&["branch","--list","hive/*"]).unwrap().is_empty());
        fs::remove_dir_all(root).unwrap();
    }
}
