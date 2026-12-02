//! 合并、证据等级、并发保护和下次检索使用隔离目录；不修改本机实际 Skill。
use super::*;

struct Fixture {root:PathBuf, skills:PathBuf, target:PathBuf, prompt:TaskPrompt, cfg:Config}
impl Fixture {
    fn new()->Self {
        let root=std::env::temp_dir().join(format!("agent-experience-test-{}",crate::run_store::unique_id()));
        let skills=root.join("skills");let target=skills.join("workflow");
        fs::create_dir_all(&target).unwrap();fs::write(target.join("SKILL.md"),"# 用户原有技能\n\n保留自定义内容。\n").unwrap();
        let mut cfg=Config::default();cfg.enabled_skills=vec!["workflow".into()];
        cfg.geometry.exe=root.join("freecad.exe").to_string_lossy().into();
        cfg.mesh.exe=root.join("gmsh.exe").to_string_lossy().into();
        cfg.qflux.root=root.join("qflux").to_string_lossy().into();
        fs::create_dir_all(&cfg.qflux.root).unwrap();
        for path in [PathBuf::from(&cfg.geometry.exe),PathBuf::from(&cfg.mesh.exe),PathBuf::from(&cfg.qflux.root).join("QFLUX.exe")] {
            fs::write(path,b"synthetic executable fingerprint").unwrap();
        }
        let records=vec![
            Observation{id:1,tool:"run_mesh".into(),ok:true,checked:true,result:"已独立回读网格，区域和边界名称与清单一致".into()},
            Observation{id:2,tool:"run_command".into(),ok:false,checked:false,result:"Unknown option --bad；参数无效，尚未定位参数来源".into()},
            Observation{id:3,tool:"qflux_execute".into(),ok:true,checked:false,result:"当前 GUI 宿主已选择，命令成功返回；未做求解验收".into()},
        ];
        let prompt=record_task(&cfg,&root.join("case"),"导入网格并核对边界名称",records,false,false).unwrap();
        Self{root,skills,target,prompt,cfg}
    }
    fn item(&self)->Candidate {
        Candidate{title:"网格导入边界核验".into(),scope:"当前工具文件身份；仅适用于相同网格交换流程".into(),
            lesson:"独立回读确认区域、边界名称均与清单一致".into(),
            action:"网格导入后按清单逐项核对区域和边界名称，再进入求解配置".into(),
            kind:Kind::Check,evidence_ids:vec![1],category:Category::Tool}
    }
    fn review(&self,item:Candidate)->Review {Review::open(&self.skills,"workflow",&self.prompt.evidence,vec![item]).unwrap()}
}
impl Drop for Fixture {fn drop(&mut self){
    // 只清理本测试在系统临时目录创建且已规范化核对的目标。
    if let (Ok(root),Ok(temp))=(fs::canonicalize(&self.root),fs::canonicalize(std::env::temp_dir())){
        if root.starts_with(temp) && root.file_name().is_some_and(|name|name.to_string_lossy().starts_with("agent-experience-test-")){
            let _=fs::remove_dir_all(root);
        }
    }
}}

#[test]
fn experience_save_preserves_skill_deduplicates_and_retrieves_relevant_rules() {
    let f=Fixture::new();let original=fs::read(f.target.join("SKILL.md")).unwrap();
    let review=f.review(f.item());
    assert_eq!(review.save(&[false],&f.cfg).unwrap(),0);
    assert_eq!(fs::read(f.target.join("SKILL.md")).unwrap(),original);
    assert_eq!(review.save(&[true],&f.cfg).unwrap(),1);
    let body=fs::read_to_string(f.target.join("SKILL.md")).unwrap();
    assert!(body.contains("保留自定义内容") && body.matches("## 已整理的任务经验").count()==1);
    assert!(f.target.join(".agent-experience-backups").is_dir());
    let second=f.review(f.item());assert!(matches!(second.merge(&second.items[0]),Merge::Duplicate));
    assert_eq!(second.save(&[true],&f.cfg).unwrap(),0);
    let found=retrieval_at(&f.skills,&f.cfg,"导入网格 核对边界名称");
    assert!(found.contains("网格导入边界核验") && found.chars().count()<2000);
    let mut other=f.cfg.clone();other.qflux.live_gui=false;
    assert!(retrieval_at(&f.skills,&other,"导入网格").is_empty());
    other=f.cfg.clone();other.enabled_skills.clear();
    assert!(retrieval_at(&f.skills,&other,"导入网格").is_empty());
}

#[test]
fn experience_merge_rejects_stale_previews_and_does_not_drop_external_edits() {
    let f=Fixture::new();
    let first=f.review(f.item());let stale=f.review(f.item());
    first.save(&[true],&f.cfg).unwrap();
    let current=fs::read(f.target.join(INDEX_PATH)).unwrap();
    assert!(stale.save(&[true],&f.cfg).is_err());
    assert_eq!(fs::read(f.target.join(INDEX_PATH)).unwrap(),current);
    let review=f.review(f.item());
    let main=f.target.join("SKILL.md");let edited=fs::read_to_string(&main).unwrap()+"\n外部编辑保留\n";
    fs::write(&main,&edited).unwrap();
    assert!(review.save(&[true],&f.cfg).is_err());
    assert_eq!(fs::read_to_string(main).unwrap(),edited);
}

#[test]
fn experience_evidence_levels_and_credentials_are_checked_before_writing() {
    let mut f=Fixture::new();let original=fs::read(f.target.join("SKILL.md")).unwrap();
    let mut item=f.item();item.evidence_ids=vec![3];
    assert!(f.review(item).save(&[true],&f.cfg).is_err(),"GUI 命令成功不能升级为求解验收");
    let mut item=f.item();item.evidence_ids=vec![999];
    assert!(f.review(item).save(&[true],&f.cfg).is_err());
    f.cfg.llm.api_key="test-private-secret-for-redaction".into();
    let mut item=f.item();item.action=f.cfg.llm.api_key.clone();
    assert!(f.review(item).save(&[true],&f.cfg).is_err());
    assert_eq!(fs::read(f.target.join("SKILL.md")).unwrap(),original);
    assert_eq!(redact("key=test-private-secret-for-redaction",&f.cfg),"key=[凭证已脱敏]");
    assert!(!redact("Bearer abcdefghijklmnop sk-abcdefghijkl",&f.cfg).contains("abcdefghijkl"));
    assert!(!observation(&f.cfg,1,"qflux_run",true,"分区已完成，退出码0").checked);
}

#[test]
fn experience_failed_transaction_restores_skill_and_keeps_backup() {
    let f=Fixture::new();let main=f.target.join("SKILL.md");let original=fs::read(&main).unwrap();
    // 用普通文件占用 references，触发第二个文件写入失败，检验第一个文件的回滚。
    fs::write(f.target.join("references"),b"keep this existing file").unwrap();
    assert!(f.review(f.item()).save(&[true],&f.cfg).is_err());
    assert_eq!(fs::read(main).unwrap(),original);
    assert_eq!(fs::read(f.target.join("references")).unwrap(),b"keep this existing file");
    assert!(f.target.join(".agent-experience-backups").is_dir());
    assert!(!f.target.join(".agent-experience.lock").exists());
}

#[test]
fn experience_existing_index_accepts_bom_but_never_overwrites_invalid_data() {
    let f=Fixture::new();f.review(f.item()).save(&[true],&f.cfg).unwrap();
    let path=f.target.join(INDEX_PATH);let mut bytes=vec![0xef,0xbb,0xbf];bytes.extend(fs::read(&path).unwrap());
    fs::write(&path,&bytes).unwrap();
    assert!(Review::open(&f.skills,"workflow",&f.prompt.evidence,vec![]).is_ok());
    fs::write(&path,b"{bad index").unwrap();
    assert!(Review::open(&f.skills,"workflow",&f.prompt.evidence,vec![]).is_err());
    assert_eq!(fs::read(path).unwrap(),b"{bad index");
    assert!(Review::open(&f.skills,"../new-skill",&f.prompt.evidence,vec![]).is_err());
}

#[test]
fn experience_skip_is_persistent_and_does_not_modify_skill() {
    let f=Fixture::new();let original=fs::read(f.target.join("SKILL.md")).unwrap();
    assert_eq!(pending(&f.root.join("case")).len(),1);
    decide(&f.prompt,false).unwrap();
    assert!(pending(&f.root.join("case")).is_empty());
    assert_eq!(fs::read(f.target.join("SKILL.md")).unwrap(),original);
    fs::remove_file(&f.prompt.evidence).unwrap();
    assert!(decide(&f.prompt,false).is_err());
}

/// 本地模拟 Ollama，只生成候选 JSON，不执行任何外部仿真和真实模型请求。
fn draft_server(content:String)->(String,std::thread::JoinHandle<()>) {
    use std::io::{Read,Write};
    use std::net::TcpListener;
    use std::time::{Duration,Instant};
    let listener=TcpListener::bind("127.0.0.1:0").unwrap();
    let url=format!("http://127.0.0.1:{}",listener.local_addr().unwrap().port());
    listener.set_nonblocking(true).unwrap();
    let server=std::thread::spawn(move||{
        let deadline=Instant::now()+Duration::from_secs(10);
        let (mut stream,_)=loop {
            match listener.accept(){
                Ok(value)=>break value,
                Err(error) if error.kind()==std::io::ErrorKind::WouldBlock && Instant::now()<deadline=>std::thread::sleep(Duration::from_millis(5)),
                Err(error)=>panic!("未收到模拟整理请求：{error}"),
            }
        };
        stream.set_nonblocking(false).unwrap();stream.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        let mut bytes=Vec::new();let mut chunk=[0u8;4096];
        loop{
            let count=stream.read(&mut chunk).unwrap();if count==0{break;}bytes.extend_from_slice(&chunk[..count]);
            if let Some(end)=bytes.windows(4).position(|part|part==b"\r\n\r\n"){
                let headers=String::from_utf8_lossy(&bytes[..end]);
                let length=headers.lines().find_map(|line|line.to_ascii_lowercase().strip_prefix("content-length:").and_then(|value|value.trim().parse::<usize>().ok())).unwrap_or(0);
                if bytes.len()>=end+4+length{break;}
            }
        }
        let body=serde_json::json!({"message":{"role":"assistant","content":content},"done":true}).to_string()+"\n";
        write!(stream,"HTTP/1.1 200 OK\r\nContent-Type: application/x-ndjson\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",body.len(),body).unwrap();
    });
    (url,server)
}

#[test]
fn experience_model_draft_is_bounded_downgrades_unverified_claims_and_waits_for_save() {
    let mut f=Fixture::new();let original=fs::read(f.target.join("SKILL.md")).unwrap();
    let mut unsupported=f.item();unsupported.title="没有验收证据的判断".into();unsupported.evidence_ids=vec![3];
    let output=serde_json::json!({"items":[f.item(),unsupported]}).to_string();
    let (url,server)=draft_server(output);
    f.cfg.llm.provider=crate::config::Provider::Ollama;f.cfg.llm.ollama_base_url=url;f.cfg.llm.ollama_model="experience-test".into();
    let review=draft_at(&f.skills,&f.cfg,&f.prompt.evidence,"workflow",&AtomicBool::new(false)).unwrap();
    server.join().unwrap();
    assert_eq!(review.items.len(),2);
    assert_eq!(review.items[0].kind,Kind::Check);
    assert_eq!(review.items[1].kind,Kind::Pending);
    assert_eq!(fs::read(f.target.join("SKILL.md")).unwrap(),original,"生成草稿不应修改技能");
    assert_eq!(review.save(&[true,false],&f.cfg).unwrap(),1);
}

/// 技能整目录升级后，旧经验按规则去重合并回新技能，并保留备份。
#[test]
fn experience_upgrade_restores_previous_entries_into_reinstalled_skill() {
    let f=Fixture::new();f.review(f.item()).save(&[true],&f.cfg).unwrap();
    let source=f.target.join("references").join("agent-experience");
    let previous=f.root.join("upgrade-previous");fs::create_dir_all(&previous).unwrap();
    for name in ["index.json","README.md"] {
        fs::copy(source.join(name),previous.join(name)).unwrap();
    }
    // 模拟重新安装：覆盖后只剩仓库正文，并自带一条不冲突的默认经验。
    let (old,_)=load_index(&source.join("index.json")).unwrap();
    let shipped=Entry{id:"shipped-rule".into(),environment:old.entries[0].environment.clone(),
        environment_note:old.entries[0].environment_note.clone(),source_task:"repo".into(),
        source_digest:"0".into(),updated:"2026-01-01 00:00:00".into(),
        item:Candidate{title:"仓库自带经验".into(),scope:"仓库默认范围".into(),lesson:"仓库说明".into(),
            action:"按仓库默认流程执行".into(),kind:Kind::Action,evidence_ids:vec![1],category:Category::Tool},
        agent_version:String::new()};
    fs::remove_dir_all(&f.target).unwrap();fs::create_dir_all(&f.target).unwrap();
    fs::write(f.target.join("SKILL.md"),"# 用户原有技能\n\n保留自定义内容。\n").unwrap();
    fs::create_dir_all(f.target.join("references").join("agent-experience")).unwrap();
    fs::write(f.target.join(INDEX_PATH),serde_json::to_vec_pretty(&Index{schema_version:1,entries:vec![shipped]}).unwrap()).unwrap();

    assert_eq!(restore_on_upgrade(&previous,&f.target).unwrap(),1);
    let body=fs::read_to_string(f.target.join("SKILL.md")).unwrap();
    assert!(body.contains("## 已整理的任务经验") && body.contains("保留自定义内容"));
    assert!(f.target.join(GUIDE_PATH).is_file() && f.target.join(".agent-experience-backups").is_dir());
    let (merged,_)=load_index(&f.target.join(INDEX_PATH)).unwrap();
    assert_eq!(merged.entries.len(),2,"旧经验与仓库自带经验都应保留");
    assert_eq!(merged.entries[0].item.title,"网格导入边界核验","旧经验应优先保留");
    // 重复升级不应产生重复条目。
    assert_eq!(restore_on_upgrade(&previous,&f.target).unwrap(),0);
    let (again,_)=load_index(&f.target.join(INDEX_PATH)).unwrap();
    assert_eq!(again.entries.len(),2);
}

/// 升级前没有经验时，升级逻辑不创建任何文件。
#[test]
fn experience_upgrade_without_previous_data_leaves_skill_untouched() {
    let f=Fixture::new();
    let original=fs::read(f.target.join("SKILL.md")).unwrap();
    let previous=f.root.join("empty-previous");fs::create_dir_all(&previous).unwrap();
    assert_eq!(restore_on_upgrade(&previous,&f.target).unwrap(),0);
    assert_eq!(fs::read(f.target.join("SKILL.md")).unwrap(),original);
    assert!(!f.target.join(INDEX_PATH).exists());
    assert!(!f.target.join(".agent-experience-backups").exists());
}

#[test]
fn experience_malformed_model_output_never_changes_the_skill() {
    let mut f=Fixture::new();let original=fs::read(f.target.join("SKILL.md")).unwrap();
    let (url,server)=draft_server("模型返回非 JSON 文本".into());
    f.cfg.llm.provider=crate::config::Provider::Ollama;f.cfg.llm.ollama_base_url=url;f.cfg.llm.ollama_model="experience-test".into();
    assert!(draft_at(&f.skills,&f.cfg,&f.prompt.evidence,"workflow",&AtomicBool::new(false)).is_err());
    server.join().unwrap();
    assert_eq!(fs::read(f.target.join("SKILL.md")).unwrap(),original);
    assert!(!f.target.join(INDEX_PATH).exists());
}
