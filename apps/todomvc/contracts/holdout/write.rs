#[test]
fn unicode_edits(){
 let mut v=vec![(4,"abc".into(),true)];
 for (a,b) in [("\u{feff}\tда\u{00a0}","да"),("\u{0085}","\u{0085}"),("🌐  💡","🌐  💡"),("  e\u{301}","e\u{301}")]{crate::write::save(&mut v,4,a,false);assert_eq!(v,vec![(4,b.into(),true)]);}
 crate::write::save(&mut v,15,"  ",true);
 crate::write::save(&mut v,16,"x",false);
 assert_eq!(v.len(),1);
}
