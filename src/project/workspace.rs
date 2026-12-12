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
/// Windows' `\\?\` form of a path, which `cmd.exe` cannot start in, written the ordinary way.
fn plain(path:PathBuf)->PathBuf{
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
        fs::remove_dir_all(root).unwrap();
    }
}
