#[test]
fn all_states(){
 for n in 0..30{
  let mut v:Vec<_>=(1..=n).map(|i|(i,String::new(),false)).collect();
  crate::bulk::set(&mut v,None,true);
  crate::bulk::set(&mut v,Some(n),false);
  crate::bulk::clear(&mut v);
  assert_eq!(v.len(),usize::from(n!=0));
  if n!=0 {assert_eq!(v[0],(n,String::new(),false));}
 }
}
