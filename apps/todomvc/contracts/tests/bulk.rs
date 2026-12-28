#[test]
fn change(){
 let mut v=vec![(5,"five".into(),false),(9,"nine".into(),false)];
 crate::bulk::set(&mut v,Some(9),true);
 crate::bulk::clear(&mut v);
 assert_eq!(v,vec![(5,"five".into(),false)]);
}
