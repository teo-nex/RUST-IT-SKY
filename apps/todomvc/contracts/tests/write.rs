#[test]
fn edit(){
 let mut v=vec![];
 crate::write::save(&mut v,4,"  Sky  ",true);
 assert_eq!(v,vec![(4,"Sky".into(),false)]);
 crate::write::save(&mut v,4," ",false);
 assert!(v.is_empty());
}
