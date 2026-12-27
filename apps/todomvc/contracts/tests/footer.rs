#[test]
fn status(){
 assert_eq!(crate::footer::stats(&[(1,"".into(),false)]),("1 item left".into(),false,false,true));
}
