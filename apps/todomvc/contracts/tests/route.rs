#[test]
fn filter(){
 let v=vec![(9,"".into(),true),(3,"".into(),false)];
 assert_eq!(crate::route::visible(&v,"#/active"),vec![3]);
}
