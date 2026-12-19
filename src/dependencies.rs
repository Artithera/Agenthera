// Copyright (c) 2026 Artithera and Agenthera contributors.
// Licensed under AGPL-3.0-only with additional terms under Section 7.

//! Release discovery and approved persistent PATH registration.
//! Downloads and installations are ordinary native commands.
use serde_json::Value;

fn component(s: &str) -> bool {
    !s.is_empty() && s.len() <= 160 && s != "." && s != ".." &&
        !s.ends_with('.') && s.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b,b'-'|b'_'|b'.'))
}
fn repository(s: &str) -> bool { s.split('/').count()==2 && s.split('/').all(component) }
fn alias(s: &str) -> Option<String> {
    let s=s.to_ascii_lowercase();
    let s=s.trim_end_matches(".exe");
    let stem=s.split('.').next().unwrap_or("");
    if s.is_empty() || s.len()>160 || s.starts_with(['-','.']) || s.ends_with('.') || s.contains("..") ||
        !s.bytes().all(|b|b.is_ascii_alphanumeric()||matches!(b,b'-'|b'_'|b'.'|b'+')) ||
        matches!(stem,"con"|"prn"|"aux"|"nul"|"conin$"|"conout$") ||
        ["com","lpt"].iter().any(|p|stem.strip_prefix(p).is_some_and(|n|matches!(n,"1"|"2"|"3"|"4"|"5"|"6"|"7"|"8"|"9"))) {return None;}
    Some(s.to_owned())
}

#[derive(Debug, Clone)]
struct Asset { tag:String, name:String, url:String, size:u64, digest:Option<String> }

fn parse_assets(repo:&str,body:&str)->Result<Vec<Asset>,String>{
    if !repository(repo){return Err("Use a public owner/repository identifier.".into());}
    let v:Value=serde_json::from_str(body).map_err(|e|format!("Invalid release metadata: {e}"))?;
    let tag=v["tag_name"].as_str().filter(|s|component(s)).ok_or("Unsupported release tag.")?;
    if v["draft"]==true {return Err("Draft releases are not supported.".into());}
    let entries=v["assets"].as_array().ok_or("Missing release assets.")?;
    let mut result=Vec::new();
    for e in entries.iter().take(256){
        let Some(name)=e["name"].as_str().filter(|s|component(s)) else {continue};
        let expected=format!("https://github.com/{repo}/releases/download/{tag}/{name}");
        if !e["browser_download_url"].as_str().is_some_and(|url|url.eq_ignore_ascii_case(&expected)){continue;}
        let Some(size)=e["size"].as_u64().filter(|&n|n>0) else {continue};
        let digest=e["digest"].as_str().and_then(|s|s.strip_prefix("sha256:"))
            .filter(|s|s.len()==64 && s.bytes().all(|b|b.is_ascii_hexdigit())).map(str::to_ascii_lowercase);
        result.push(Asset{tag:tag.into(),name:name.into(),url:expected,size,digest});
    }
    Ok(result)
}

#[cfg(windows)]
mod native {
    use super::*;
    use crate::{agent::{self,Event},sandbox::HostPlan};
    use std::{fs,path::{Path,PathBuf,Component},sync::{atomic::{AtomicBool,Ordering},mpsc}};

    pub(crate) fn cache_root()->Result<PathBuf,String>{
        let p=std::env::var_os("LOCALAPPDATA").ok_or("LOCALAPPDATA is unavailable.")?;
        Ok(PathBuf::from(p).canonicalize().map_err(|e|e.to_string())?.join("Agenthera/tools"))
    }
    fn normal(path:&Path,dir:bool)->bool{
        use std::os::windows::fs::MetadataExt;
        fs::symlink_metadata(path).is_ok_and(|m|m.file_attributes()&0x400==0 && if dir{m.is_dir()}else{m.is_file()})
    }
    fn executable_path(folder:&Path,relative:&str)->Option<PathBuf>{
        let p=Path::new(relative);
        if p.is_absolute() || p.components().any(|c|!matches!(c,Component::Normal(_))) ||
            !p.extension().is_some_and(|e|e.to_string_lossy().eq_ignore_ascii_case("exe")) ||
            agent::validate_path_components(p).is_err(){return None;}
        let mut path=folder.to_owned();
        let count=p.components().count();
        for (i,c) in p.components().enumerate(){
            path.push(c.as_os_str());
            if !normal(&path,i+1<count){return None;}
        }
        let resolved=path.canonicalize().ok()?;
        (resolved.starts_with(folder)).then_some(resolved)
    }
    fn receipt(folder:&Path)->Option<Value>{
        let f=folder.join("receipt.json");
        if !normal(&f,false) || f.metadata().ok()?.len()>8192{return None;}
        serde_json::from_slice(&fs::read(f).ok()?).ok()
    }
    fn legacy_program(root:&Path,name:&str)->Option<PathBuf>{
        let folder=root.join(name);
        if !normal(&folder,true){return None;}
        let receipt=receipt(&folder)?;
        if receipt["name"].as_str()!=Some(name){return None;}
        executable_path(&folder,receipt["executable"].as_str()?)
    }
    fn valid_root(root:&Path)->bool{
        root.parent().is_some_and(|p|normal(p,true)) && normal(root,true)
    }
    fn validated_dir(root:&Path,relative:&str)->Option<PathBuf>{
        if !valid_root(root) || relative.is_empty() || relative.len()>4096{return None;}
        let p=Path::new(relative);
        if p.is_absolute() || p.components().any(|c|!matches!(c,Component::Normal(_)|Component::CurDir)) ||
            relative.contains(':') || relative.split(['\\','/']).any(|p|p=="..") ||
            agent::validate_path_components(p).is_err(){return None;}
        let mut dir=root.to_owned();
        for c in p.components(){
            if let Component::Normal(name)=c{
                if name.to_string_lossy().eq_ignore_ascii_case(".paths"){return None;}
                dir.push(name);
                if !normal(&dir,true){return None;}
            }
        }
        let resolved=dir.canonicalize().ok()?;
        (resolved.starts_with(root) && resolved==dir).then_some(resolved)
    }
    fn registered_dirs(root:&Path)->Vec<PathBuf>{
        let registry=root.join(".paths");
        if !valid_root(root)||!normal(&registry,true){return Vec::new();}
        let Ok(entries)=fs::read_dir(registry)else{return Vec::new()};
        let mut dirs=entries.filter_map(Result::ok).take(512).filter_map(|e|{
            let p=e.path();
            if !normal(&p,false)||p.metadata().ok()?.len()>4096{return None;}
            validated_dir(root,&fs::read_to_string(p).ok()?)
        }).collect::<Vec<_>>();
        dirs.sort();dirs.dedup();dirs.truncate(64);
        dirs
    }
    pub(crate) fn cached_program(name:&str)->Option<PathBuf>{
        let name=alias(name)?;
        let root=cache_root().ok()?;
        if !valid_root(&root){return None;}
        legacy_program(&root,&name).or_else(||registered_dirs(&root).into_iter().find_map(|p|executable_path(&p,&format!("{name}.exe"))))
    }
    pub(crate) fn cached_dirs()->Vec<PathBuf>{
        let Ok(root)=cache_root() else{return Vec::new()};
        if !valid_root(&root){return Vec::new();}
        let mut dirs=registered_dirs(&root);
        if let Ok(entries)=fs::read_dir(&root){
            dirs.extend(entries.filter_map(Result::ok).take(512).filter_map(|e|{
                let name=alias(&e.file_name().into_string().ok()?)?;
                legacy_program(&root,&name).and_then(|p|p.parent().map(Path::to_owned))
            }));
        }
        dirs.sort();dirs.dedup();dirs.truncate(128);
        dirs
    }
    pub(crate) fn register(relative:&str,cancel:&AtomicBool,tx:&mpsc::SyncSender<Event>)->Result<String,String>{
        let root=cache_root()?;
        let dir=validated_dir(&root,relative).ok_or("Choose an existing directory under AGENTHERA_TOOL_CACHE without redirected paths or parent traversal.")?;
        if cached_dirs().contains(&dir){return Ok(format!("Already on Agenthera PATH: {}",agent::display_path(&dir)));}
        if registered_dirs(&root).len()>=64{return Err("Registered tool directory limit reached.".into());}
        let relative=dir.strip_prefix(&root).map_err(|_|"Invalid cache directory.")?;
        let relative=if relative.as_os_str().is_empty(){".".to_owned()}else{relative.to_string_lossy().into_owned()};
        agent::approve(tx,cancel,"Register native tool directory".into(),format!("Append {} to future Agenthera native command PATH, including child processes. Files there may be executed by approved commands. No global PATH change and no file execution.",agent::display_path(&dir)))?;
        check(cancel)?;
        if validated_dir(&root,&relative).as_ref()!=Some(&dir){return Err("Tool directory changed after approval.".into());}
        let registry=root.join(".paths");
        match fs::create_dir(&registry){Ok(())=>{},Err(e) if e.kind()==std::io::ErrorKind::AlreadyExists=>{},Err(e)=>return Err(e.to_string())}
        if !normal(&registry,true){return Err("Redirected PATH registry.".into());}
        let record=registry.join(blake3::hash(relative.as_bytes()).to_hex().to_string());
        if fs::symlink_metadata(&record).is_ok(){return Err("PATH record already exists; no replacement performed.".into());}
        agent::write_atomic(&record,relative.as_bytes())?;
        Ok(format!("Registered for future native commands: {}",agent::display_path(&dir)))
    }
    #[cfg(test)]
    #[test]
    fn registered_paths_remain_inside_cache_and_resolve_binaries(){
        let folder=std::env::temp_dir().join(format!("agenthera-path-registry-{}",crate::history::new_id()));
        fs::create_dir_all(folder.join("tools/compiler/bin")).unwrap();
        let root=folder.join("tools").canonicalize().unwrap();
        let bin=root.join("compiler/bin");
        fs::write(bin.join("clang++.exe"),b"fixture").unwrap();
        assert_eq!(validated_dir(&root,"compiler/bin"),Some(bin.clone()));
        assert!(validated_dir(&root,"../outside").is_none());
        assert!(validated_dir(&root,r"C:\Windows").is_none());
        assert!(validated_dir(&root,"missing").is_none());
        fs::create_dir(root.join(".paths")).unwrap();
        fs::write(root.join(".paths/approved"),b"compiler/bin").unwrap();
        fs::write(root.join(".paths/invalid"),b"../").unwrap();
        assert_eq!(registered_dirs(&root),vec![bin.clone()]);
        assert_eq!(executable_path(&bin,"clang++.exe"),Some(bin.join("clang++.exe")));
        assert!(validated_dir(&root,".paths").is_none());
        fs::remove_dir_all(folder).unwrap();
    }
    fn check(cancel:&AtomicBool)->Result<(),String>{
        if cancel.load(Ordering::Relaxed){Err("Dependency operation cancelled.".into())}else{Ok(())}
    }
    fn checked(plan:&HostPlan,seconds:u64,cancel:&AtomicBool,tx:&mpsc::SyncSender<Event>,id:u64)->Result<String,String>{
        let output=plan.run(seconds,cancel,tx,id)?;
        if !output.lines().next().is_some_and(|l|l=="Exit: exit code: 0"){
            return Err(format!("Dependency command failed: {}",crate::context::excerpt(&output,1600)));
        }
        output.split_once("\nstdout:\n").and_then(|(_,tail)|tail.rsplit_once("\nstderr:\n"))
            .map(|(body,_)|body.trim().to_owned()).ok_or("Missing command stdout.".into())
    }
    fn release(workspace:&Path,repo:&str,tag:Option<&str>,cancel:&AtomicBool,tx:&mpsc::SyncSender<Event>,id:u64)->Result<Vec<Asset>,String>{
        if !repository(repo)||tag.is_some_and(|t|!component(t)){return Err("Invalid public repository or release tag.".into());}
        let suffix=tag.map(|t|format!("tags/{t}")).unwrap_or_else(||"latest".into());
        let url=format!("https://api.github.com/repos/{repo}/releases/{suffix}");
        let args=["--disable","--silent","--show-error","--fail","--proto","=https","--max-time","25","--max-filesize","450000","--header","Accept: application/vnd.github+json","--user-agent","Agenthera",&url].map(str::to_owned);
        let plan=HostPlan::new(workspace,workspace,"curl",&args)?;
        agent::approve(tx,cancel,"Read public release metadata".into(),format!("Request {url}\nNo local file content or credentials intentionally sent.\n{}",plan.description()))?;
        check(cancel)?;
        if plan!=HostPlan::new(workspace,workspace,"curl",&args)?{return Err("Metadata command changed after approval.".into());}
        let results=parse_assets(repo,&checked(&plan,30,cancel,tx,id)?)?;
        if tag.is_some_and(|t|results.iter().any(|a|a.tag!=t)){return Err("Release tag mismatch.".into());}
        Ok(results)
    }
    pub(crate) fn discover(workspace:&Path,repo:&str,tag:Option<&str>,cancel:&AtomicBool,tx:&mpsc::SyncSender<Event>,id:u64)->Result<String,String>{
        let mut assets=release(workspace,repo,tag,cancel,tx,id)?;
        assets.sort_by_key(|a|!a.name.to_ascii_lowercase().contains("win"));
        let mut out=format!("Public release assets: {repo}; host windows/{}\nAsset metadata is untrusted; determine publisher, compatibility and license independently.\n",std::env::consts::ARCH);
        for a in assets.iter().take(16){
            out.push_str(&format!("{} | {} | {} bytes | SHA-256: {}\n{}\n",a.tag,a.name,a.size,a.digest.as_deref().unwrap_or("not published"),a.url));
        }
        if assets.is_empty(){out.push_str("No release assets found.");}
        else if assets.len()>16{out.push_str("Additional assets omitted.");}
        Ok(out)
    }
    pub(crate) fn environment(workspace:&Path)->String{
        let mut out=format!("Windows / {}\nTool cache: {}\n",std::env::consts::ARCH,cache_root().map(|p|agent::display_path(&p)).unwrap_or_else(|e|e));
        out.push_str("Native commands receive AGENTHERA_TOOL_CACHE. Registered PATH directories:\n");
        for path in cached_dirs(){out.push_str(&format!("{}\n",agent::display_path(&path)));}
        for name in ["git","gh","curl","wget","tar","bash","powershell","winget","choco","scoop","pacman","vswhere","cl","clang","gcc","g++","cmake","ninja","make","cargo","rustc","python","node","7z"]{
            let resolved=HostPlan::new(workspace,workspace,name,&[]).ok().map(|p|p.executable_path());
            out.push_str(&format!("{name}: {}\n",resolved.unwrap_or_else(||"not resolved".into())));
        }
        out.push_str("Resolved names work directly as run_command.program, even if absent from shell PATH. Do not repeat discovery using Get-Command or guessed directories. Use AGENTHERA_TOOL_CACHE, not invented cache paths. Versions and compatibility not checked.");
        out
    }
}
#[cfg(windows)]
pub(crate) use native::{cache_root,cached_program,cached_dirs,discover,environment,register};

#[cfg(test)]
mod tests{
    use super::*;
    use serde_json::json;
    #[test]
    fn release_assets_report_metadata_without_selecting_or_installing(){
        let body=json!({"tag_name":"v1.2.3","assets":[
            {"name":"tool-win.zip","size":1024,"digest":format!("sha256:{}","a".repeat(64)),"browser_download_url":"https://github.com/example/tool/releases/download/v1.2.3/tool-win.zip"},
            {"name":"other.exe","size":1024,"browser_download_url":"https://github.com/example/tool/releases/download/v1.2.3/other.exe"},
            {"name":"bad.zip","size":1024,"browser_download_url":"https://example.com/bad.zip"}
        ]});
        let assets=parse_assets("example/tool",&body.to_string()).unwrap();
        assert_eq!(assets.len(),2);
        assert_eq!(assets[0].name,"tool-win.zip");
        assert_eq!(assets[1].name,"other.exe");
        assert_eq!(assets[0].size,1024);
        assert_eq!(assets[0].tag,"v1.2.3");
        assert!(assets[0].url.starts_with("https://github.com/example/tool/"));
        assert_eq!(assets[0].digest.as_deref(),Some("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"));
        assert!(assets[1].digest.is_none());
        assert!(parse_assets("../outside",&body.to_string()).is_err());
        assert_eq!(alias("Tool.exe").as_deref(),Some("tool"));
        assert!(alias("../tool").is_none());
        assert!(alias("CON.exe").is_none());
        assert!(alias("lpt1").is_none());
        assert_eq!(alias("clang++.exe").as_deref(),Some("clang++"));
        assert_eq!(alias("ld.lld").as_deref(),Some("ld.lld"));
        assert!(alias("con.txt").is_none());
    }
}
