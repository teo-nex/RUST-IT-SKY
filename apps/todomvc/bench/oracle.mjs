// Execute the pinned upstream ES6 store + model + controller + template in Node.
// Observe callback state instead of claiming DOM parity.
import Store from "../original/store.js";
import Model from "../original/model.js";
import Controller from "../original/controller.js";
import Template from "../original/template.js";

const handlers = {}, fields = {};
const view = {
  bindCallback(name, callback) { handlers[name] = callback; },
  render(name, value) { fields[name] = value; }
};
const model = new Model(new Store("sky-replay"));
const controller = new Controller(model, view);
const template = new Template();
let todos = [], hash = "#/";
controller.setView(hash);
function emit(op, id=0, text="", done=false) {
  switch(op) {
    case "add": handlers.newTodo(text); break;
    case "edit":
    case "cancel":
      handlers.itemEdit({id});
      if(op === "cancel") handlers.itemEditCancel({id});
      else handlers.itemEditDone({id, title:text});
      break;
    case "delete": handlers.itemRemove({id}); break;
    case "toggle": handlers.itemToggle({id, completed:done}); break;
    case "all": handlers.toggleAll({completed:done}); break;
    case "clear": handlers.removeCompleted(); break;
    case "route": hash = text; controller.setView(hash); break;
    default: throw Error(op);
  }
  model.read(rows=>{todos=rows;});
  // Re-query the active list via the original display method (it normally patches the DOM incrementally).
  controller[{"#/":"showAll","#/active":"showActive","#/completed":"showCompleted"}[hash]]();
  const footer = [template.itemCounter(fields.updateElementCount).replace(/<\/?strong>/g,""),
    fields.clearCompletedButton.visible, fields.toggleAll.checked, fields.contentBlockVisibility.visible];
  const state = [todos.map(t=>[t.id,t.title,t.completed]),fields.showEntries.map(t=>t.id),footer,hash];
  console.log(JSON.stringify([[op,id,text,done],state]));
}
emit("route",0,"#/"); emit("add",0,"  ");emit("add",0,"  Sky  ");emit("add",0,"Sky");
emit("toggle",1,"",true);emit("route",0,"#/completed");emit("cancel",1,"discard");
emit("edit",1,"  revised  ");emit("edit",1," ");emit("all",0,"",true);emit("clear");
let seed=20261227;
function draw(n) { seed=(Math.imul(seed,1664525)+1013904223)>>>0;return Math.floor(seed*n/4294967296); }
const titles=[" Работа ","🌐","\uFEFF α ","\u0085","A","A","<>&","  ","a\tb","e\u0301","字","\u202fX"];
const routes=["#/","#/active","#/completed"];
for(let step=0;step<1536;step++){
  const op=todos.length===0 ? "add" : ["add","add","add","edit","cancel","delete","toggle","all","clear","route","route","toggle"][draw(12)];
  const id=todos[draw(todos.length)]?.id ?? 0;
  emit(op,id,op==="route"?routes[draw(3)]:titles[draw(titles.length)],!!draw(2));
}
