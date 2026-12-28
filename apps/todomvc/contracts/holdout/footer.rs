#[test]
fn counts(){
 assert_eq!(crate::footer::stats(&[]),("0 items left".into(),false,true,false));
 for n in 1..16 {
  for done in 0..=n{
   let v:Vec<_>=(0..n).map(|i|(i,"a".to_string(),i<done)).collect();
   let plural=if n-done==1 {""} else {"s"};
   assert_eq!(crate::footer::stats(&v),(format!("{} item{} left",n-done,plural),done>0,n==done,true));
  }
 }
}
