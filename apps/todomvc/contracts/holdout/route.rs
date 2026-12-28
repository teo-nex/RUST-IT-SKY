#[test]
fn order(){
 let v=vec![(5,"".into(),true),(2,"".into(),true),(7,"".into(),false)];
 for hash in ["","#/","#/other"]{assert_eq!(crate::route::visible(&v,hash),vec![5,2,7]);}
 assert_eq!(crate::route::visible(&v,"#/completed"),vec![5,2]);
 assert!(crate::route::visible(&[],"#/active").is_empty());
}
