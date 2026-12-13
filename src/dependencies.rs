// Copyright (c) 2026 Artithera and Agenthera contributors.
// Licensed under AGPL-3.0-only with additional terms under Section 7.

//! Generic release discovery and an explicitly approved portable tool cache.
//! No dependency catalog, automatic source builds or project-specific recipes.
use serde_json::Value;

fn component(s: &str) -> bool {
    !s.is_empty() && s.len() <= 160 && s != "." && s != ".." &&
        !s.ends_with('.') && s.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b,b'-'|b'_'|b'.'))
}
fn repository(s: &str) -> bool { s.split('/').count()==2 && s.split('/').all(component) }
fn alias(s: &str) -> Option<String> {
    let s=s.to_ascii_lowercase();
    let s=s.trim_end_matches(".exe");
    if !component(s) || s.contains('.') || s.starts_with('-') ||
        matches!(s,"con"|"prn"|"aux"|"nul"|"conin$"|"conout$") ||
        ["com","lpt"].iter().any(|p|s.strip_prefix(p).is_some_and(|n|matches!(n,"1"|"2"|"3"|"4"|"5"|"6"|"7"|"8"|"9"))) {return None;}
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

fn select_asset<'a>(list:&'a [Asset],name:&str)->Result<&'a Asset,String>{
    let mut matches=list.iter().filter(|a|a.name==name);
    let a=matches.next().ok_or("Exact asset name not found in release.")?;
    if matches.next().is_some(){return Err("Ambiguous release asset.".into());}
    let lower=a.name.to_ascii_lowercase();
    if !(lower.ends_with(".zip") || lower.ends_with(".exe")) || a.size>256*1024*1024 || a.digest.is_none(){
        return Err("Cache accepts portable ZIP or EXE assets up to 256 MiB with published SHA-256 metadata. For other formats use an explicitly approved installation method.".into());
    }
    Ok(a)
}

#[cfg(windows)]
mod native {
    use super::*;
    use crate::{agent::{self,Event},sandbox::HostPlan};
    use std::{fs,path::{Path,PathBuf,Component},sync::{atomic::{AtomicBool,Ordering},mpsc}};
    use base64::{Engine as _,engine::general_purpose::STANDARD};

    fn root()->Result<PathBuf,String>{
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
    pub(crate) fn cached_program(name:&str)->Option<PathBuf>{
        let name=alias(name)?;
        let root=root().ok()?;
        if !normal(root.parent()?,true)||!normal(&root,true){return None;}
        let folder=root.join(&name);
        if !normal(&folder,true){return None;}
        let receipt=receipt(&folder)?;
        if receipt["name"].as_str()!=Some(name.as_str()){return None;}
        executable_path(&folder,receipt["executable"].as_str()?)
    }
    pub(crate) fn cached_dirs()->Vec<PathBuf>{
        let Ok(root)=root() else{return Vec::new()};
        if !normal(&root,true){return Vec::new();}
        let Ok(entries)=fs::read_dir(root) else{return Vec::new()};
        entries.filter_map(Result::ok).take(512).filter_map(|e|{
            let name=e.file_name().into_string().ok()?;
            cached_program(&name).and_then(|p|p.parent().map(Path::to_owned))
        }).collect()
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
    pub(crate) fn resolve(workspace:&Path,name:&str)->Result<String,String>{
        if alias(name).is_none(){return Err("Supply a bare executable name.".into());}
        let found=HostPlan::new(workspace,workspace,name,&[]).ok();
        Ok(match found{
            Some(p)=>format!("Resolved: {}",p.executable_path()),
            None=>format!("{name}: not resolved. No known installation in this environment. Public releases, package managers and source repositories are separate acquisition options."),
        })
    }
    pub(crate) fn environment(workspace:&Path)->String{
        let mut out=format!("Windows / {}\nTool cache: {}\n",std::env::consts::ARCH,root().map(|p|agent::display_path(&p)).unwrap_or_else(|e|e));
        for name in ["git","curl","bash","powershell","winget","choco","scoop","pacman","vswhere","cl","clang","gcc","g++","cmake","ninja","make","cargo","rustc","python","node","7z"]{
            let resolved=HostPlan::new(workspace,workspace,name,&[]).ok().map(|p|p.executable_path());
            out.push_str(&format!("{name}: {}\n",resolved.unwrap_or_else(||"not resolved".into())));
        }
        out.push_str("Resolution only; versions and compatibility not checked.");
        out
    }
    struct Stage(PathBuf);
    impl Drop for Stage{fn drop(&mut self){let _=fs::remove_dir_all(&self.0);}}
    fn quote(s:&str)->String{format!("'{}'",s.replace('\'',"''"))}

    fn unpack_script(download:&Path,payload:&Path,asset:&Asset)->String{
        let header=format!("$ErrorActionPreference='Stop'; $file={}; $root={}; $sha={}; $size={};\n",
            quote(&agent::display_path(download)),quote(&agent::display_path(payload)),quote(asset.digest.as_deref().unwrap_or("")),asset.size);
        let common=r#"
if ((Get-Item -LiteralPath $file).Length -ne $size) { throw 'Release size mismatch' }
if ((Get-FileHash -LiteralPath $file -Algorithm SHA256).Hash.ToLowerInvariant() -ne $sha) { throw 'Release SHA-256 mismatch' }
[IO.Directory]::CreateDirectory($root) | Out-Null
"#;
        if asset.name.to_ascii_lowercase().ends_with(".exe"){
            return header+common+&format!("Copy-Item -LiteralPath $file -Destination ([IO.Path]::Combine($root,{})) -ErrorAction Stop\n",quote(&asset.name));
        }
        header+common+r#"
Add-Type -AssemblyName System.IO.Compression.FileSystem
$archive=[IO.Compression.ZipFile]::OpenRead($file)
try {
  if ($archive.Entries.Count -gt 50000) { throw 'Archive entry limit exceeded' }
  [long]$total=0
  foreach ($entry in $archive.Entries) {
    $name=$entry.FullName.Replace('\','/')
    $directory=$name.EndsWith('/')
    if ($directory) { $name=$name.TrimEnd('/') }
    if (!$name -or $name.StartsWith('/') -or $name.Contains(':')) { throw 'Unsafe ZIP path' }
    foreach ($part in $name.Split('/')) {
      if (!$part -or $part -eq '.' -or $part -eq '..' -or $part -match '[<>:"|?*\x00-\x1f]' -or $part.EndsWith('.') -or $part.EndsWith(' ') -or $part -match '^(CON|PRN|AUX|NUL|COM[1-9¹²³]|LPT[1-9¹²³])(\.|$)') { throw 'Unsafe ZIP component' }
    }
    $target=[IO.Path]::GetFullPath([IO.Path]::Combine($root,$name))
    if (!$target.StartsWith($root+[IO.Path]::DirectorySeparatorChar,[StringComparison]::OrdinalIgnoreCase)) { throw 'ZIP path escapes staging directory' }
    $total += $entry.Length
    if ($total -gt 1073741824 -or $entry.Length -gt 536870912) { throw 'Archive expansion limit exceeded' }
    if ($directory) { [IO.Directory]::CreateDirectory($target) | Out-Null }
    else {
      [IO.Directory]::CreateDirectory([IO.Path]::GetDirectoryName($target)) | Out-Null
      [IO.Compression.ZipFileExtensions]::ExtractToFile($entry,$target,$false)
    }
  }
} finally { $archive.Dispose() }
"#
    }
    fn find_executable(payload:&Path,name:&str)->Result<PathBuf,String>{
        let mut pending=vec![payload.to_owned()];
        let mut found=Vec::new();
        let mut count=0;
        while let Some(dir)=pending.pop(){
            if !normal(&dir,true){return Err("Redirected archive directory.".into());}
            for entry in fs::read_dir(dir).map_err(|e|e.to_string())?{
                let entry=entry.map_err(|e|e.to_string())?;
                count+=1;
                if count>50000{return Err("Archive search limit exceeded.".into());}
                let p=entry.path();
                if normal(&p,true){pending.push(p);}
                else if normal(&p,false) && entry.file_name().to_string_lossy().eq_ignore_ascii_case(&format!("{name}.exe")){found.push(p);}
            }
        }
        if found.len()!=1{return Err(format!("Expected exactly one {name}.exe; found {}. Supply the actual executable path inside the archive.",found.len()));}
        Ok(found.remove(0))
    }
    pub(crate) fn install(workspace:&Path,args:&Value,cancel:&AtomicBool,tx:&mpsc::SyncSender<Event>,id:u64)->Result<String,String>{
        let name=alias(args["name"].as_str().ok_or("Missing tool name.")?).ok_or("Invalid tool name.")?;
        let repo=args["repository"].as_str().ok_or("Missing repository.")?;
        let tag=args["tag"].as_str().ok_or("Missing release tag.")?;
        let asset_name=args["asset"].as_str().ok_or("Missing asset filename.")?;
        if let Some(path)=cached_program(&name){return Ok(format!("Already cached: {}. No replacement performed.",agent::display_path(&path)));}
        if let Ok(p)=HostPlan::new(workspace,workspace,&name,&[]){return Ok(format!("Already installed: {}. No replacement performed.",p.executable_path()));}
        let list=release(workspace,repo,Some(tag),cancel,tx,id)?;
        let asset=select_asset(&list,asset_name)?;
        agent::validate_path_components(Path::new(&asset.name))?;
        let cache=root()?;
        let final_dir=cache.join(&name);
        if fs::symlink_metadata(&final_dir).is_ok(){return Err("Cache name already exists; no overwrite performed.".into());}
        let stage_path=cache.join(format!(".stage-{}",crate::history::new_id()));
        let download=stage_path.join("download");
        let payload=stage_path.join("payload");
        let dl=["--disable","--fail","--silent","--show-error","--location","--proto","=https","--proto-redir","=https","--max-redirs","5","--max-time","240","--max-filesize",&asset.size.to_string(),"--output",&agent::display_path(&download),&asset.url].map(str::to_owned);
        let script=unpack_script(&download,&payload,asset);
        let encoded=STANDARD.encode(script.encode_utf16().flat_map(u16::to_le_bytes).collect::<Vec<_>>());
        let extract=["-NoProfile","-NonInteractive","-EncodedCommand",&encoded].map(str::to_owned);
        let get=HostPlan::new(workspace,workspace,"curl",&dl)?;
        let unpack=HostPlan::new(workspace,workspace,"powershell",&extract)?;
        agent::approve(tx,cancel,format!("Cache portable tool {name}"),format!("Model-selected publisher: {repo}\nRelease: {tag}\nAsset: {}\nURL: {}\nSize: {} bytes\nSHA-256: {}\nDestination: {}\nExecutable inside archive: {}\nVerify size and published hash, extract regular files into private staging and cache. The publisher is not independently certified. No binary will be executed, no administrator elevation or global PATH change.",
            asset.name,asset.url,asset.size,asset.digest.as_deref().unwrap_or(""),agent::display_path(&final_dir),args["executable"].as_str().unwrap_or("unique matching executable name")))?;
        check(cancel)?;
        for dir in [cache.parent().ok_or("Invalid tool cache path.")?,cache.as_path()]{
            match fs::create_dir(dir){Ok(())=>{},Err(e) if e.kind()==std::io::ErrorKind::AlreadyExists=>{},Err(e)=>return Err(e.to_string())}
            if !normal(dir,true){return Err("Tool cache path is redirected.".into());}
        }
        fs::create_dir(&stage_path).map_err(|e|e.to_string())?;
        let stage=Stage(stage_path);
        if get!=HostPlan::new(workspace,workspace,"curl",&dl)? || unpack!=HostPlan::new(workspace,workspace,"powershell",&extract)?{
            return Err("Dependency command changed after approval.".into());
        }
        let _=tx.send(Event::Activity(format!("Downloading release asset {}",asset.name)));
        checked(&get,250,cancel,tx,id)?;
        check(cancel)?;
        checked(&unpack,120,cancel,tx,id)?;
        check(cancel)?;
        let exe=if let Some(relative)=args["executable"].as_str(){
            executable_path(&payload,relative).ok_or("Invalid or missing executable inside the downloaded asset.")?
        }else{find_executable(&payload,&name)?};
        let relative=exe.strip_prefix(&stage.0).map_err(|_|"Executable escapes staging.")?.to_string_lossy().into_owned();
        let receipt=serde_json::json!({"name":name,"repository":repo,"tag":tag,"asset":asset.name,"sha256":asset.digest,"executable":relative});
        fs::write(stage.0.join("receipt.json"),receipt.to_string()).map_err(|e|e.to_string())?;
        fs::remove_file(&download).map_err(|e|e.to_string())?;
        check(cancel)?;
        if fs::symlink_metadata(&final_dir).is_ok(){return Err("Cache entry appeared during installation; no overwrite performed.".into());}
        fs::rename(&stage.0,&final_dir).map_err(|e|format!("Cannot publish tool cache: {e}"))?;
        let path=cached_program(&name).ok_or("Published tool could not be resolved.")?;
        Ok(format!("Cached portable executable: {}\nRelease hash verified; publisher authenticity, architecture and runtime behavior not independently verified. Run with program={name:?} after approval to validate it. No executable has been run.",agent::display_path(&path)))
    }
}
#[cfg(windows)]
pub(crate) use native::{cached_program,cached_dirs,discover,resolve,environment,install};

#[cfg(test)]
mod tests{
    use super::*;
    use serde_json::json;
    #[test]
    fn release_assets_require_exact_repository_and_integrity_metadata(){
        let body=json!({"tag_name":"v1.2.3","assets":[
            {"name":"tool-win.zip","size":1024,"digest":format!("sha256:{}","a".repeat(64)),"browser_download_url":"https://github.com/example/tool/releases/download/v1.2.3/tool-win.zip"},
            {"name":"other.exe","size":1024,"browser_download_url":"https://github.com/example/tool/releases/download/v1.2.3/other.exe"},
            {"name":"bad.zip","size":1024,"browser_download_url":"https://example.com/bad.zip"}
        ]});
        let assets=parse_assets("example/tool",&body.to_string()).unwrap();
        assert_eq!(assets.len(),2);
        let chosen=select_asset(&assets,"tool-win.zip").unwrap();
        assert_eq!(chosen.size,1024);
        assert_eq!(chosen.tag,"v1.2.3");
        assert!(chosen.url.starts_with("https://github.com/example/tool/"));
        assert!(select_asset(&assets,"other.exe").is_err());
        assert!(select_asset(&assets,"bad.zip").is_err());
        assert!(parse_assets("../outside",&body.to_string()).is_err());
        assert_eq!(alias("Tool.exe").as_deref(),Some("tool"));
        assert!(alias("../tool").is_none());
        assert!(alias("CON.exe").is_none());
        assert!(alias("lpt1").is_none());
    }
}
