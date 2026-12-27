// Build from repository root with swift research/depth/render.swift
import AppKit
import CoreGraphics
import ImageIO

let fm=FileManager.default
let out=URL(fileURLWithPath:"research/depth")
let preview=URL(fileURLWithPath:".lab/study/previews")
try fm.createDirectory(at:preview,withIntermediateDirectories:true)
let w: CGFloat=1080, h: CGFloat=1350
func color(_ hex:Int)->NSColor{ NSColor(srgbRed:CGFloat(hex>>16)/255,green:CGFloat((hex>>8)&255)/255,blue:CGFloat(hex&255)/255,alpha:1) }
let ink=color(0x102626), paper=color(0xF5F3EB), orange=color(0xFF7146), fire=color(0xC6441A)
let mint=color(0xA4F5CA), deep=color(0x00674F), ash=color(0x435E5B), fog=color(0xB6CFCA)
let ocean=color(0x1C3938), chalk=color(0xD6DDD2), slate=color(0xCBDBD2)
let bold="HelveticaNeue-Bold", regular="HelveticaNeue", medium="HelveticaNeue-Medium", mono="Menlo-Bold"
func rect(_ x:CGFloat,_ y:CGFloat,_ width:CGFloat,_ height:CGFloat,_ c:NSColor,_ r:CGFloat=0){
    c.setFill()
    NSBezierPath(roundedRect:NSRect(x:x,y:y,width:width,height:height),xRadius:r,yRadius:r).fill()
}
func label(_ str:String,_ x:CGFloat,_ y:CGFloat,_ size:CGFloat,_ font:String,_ c:NSColor,_ maxW:CGFloat=938,_ align:String="left"){
    let f=NSFont(name:font,size:size)!
    let a:NSAttributedString = NSAttributedString(string:str,attributes:[.font:f,.foregroundColor:c])
    let actual=a.size().width
    if actual>maxW+0.5 {
        let smaller=floor(size*maxW/actual)
        if smaller < size*0.93 {print("fit", Int(size),Int(smaller),str)}
        label(str,x,y,smaller,font,c,maxW,align)
        return
    }
    let left=x-(align=="right" ? actual : (align=="center" ? actual/2 : 0))
    a.draw(at:NSPoint(x:left,y:y))
}
func lines(_ body:[String],_ y:CGFloat,_ size:CGFloat,_ step:CGFloat,_ c:NSColor,_ font:String=regular,_ x:CGFloat=70,_ maxW:CGFloat=940){
    for (i,s) in body.enumerated(){label(s,x,y+CGFloat(i)*step,size,font,c,maxW)}
}
func bullet(_ x:CGFloat,_ y:CGFloat,_ r:CGFloat,_ col:NSColor){
    col.setFill()
    NSBezierPath(ovalIn:NSRect(x:x-r,y:y-r,width:r*2,height:r*2)).fill()
}
func frame(_ idx:Int,_ section:String,_ dark:Bool){
    let text=dark ? paper : ink, dim=dark ? fog : ash, stroke=dark ? ash : slate
    rect(0,0,w,h,dark ? ink : paper)
    for i in 0..<3 {let x=CGFloat(80+i*27);bullet(x,73,10,i==0 ? (dark ? orange:fire):text)}
    label("RUST IT SKY",163,55,28,mono,text)
    label(section,1010,55,26,mono,dim,600,"right")
    rect(70,121,940,2,stroke)
    rect(70,1248,940,2,stroke)
    label("SKY SWARM    /    TERRA 6.1",70,1278,23,mono,dim)
    label("0\(idx)   /   05",1010,1278,23,mono,text,240,"right")
}
func row(_ top:CGFloat,_ colors:[NSColor],_ names:[String],_ text:NSColor){
    for i in 0..<3 {
        let x=CGFloat(70+i*326)
        if i<2{rect(x+288,top+53,45,4,text)}
        rect(x,top,288,110,colors[i],14)
        label(names[i],x+144,top+32,34,bold,ink,261,"center")
    }
}
func page1(){
    frame(1,"ПЕРЕНОС НА RUST",true)
    lines(["Одна правка."],184,113,116,mint,bold)
    lines(["Сколько кода","агенты напишут","повторно?"],310,104,111,paper,bold)
    label("Передаём код зависимостей",70,735,37,medium,paper)
    label("3 модуля",1010,735,37,bold,orange,230,"right")
    row(806,[orange,orange,orange],["Расписание","Маршруты","Риски"],fog)
    label("Передаём только сигнатуры",70,967,37,medium,paper)
    label("1 модуль",1010,967,37,bold,mint,230,"right")
    row(1038,[orange,mint,mint],["Расписание","Маршруты","Риски"],fog)
    bullet(82,1198,10,orange)
    label("Генерируем снова",110,1176,30,medium,paper)
    bullet(542,1198,10,mint)
    label("Берём из кеша",570,1176,30,medium,paper)
}
func page2(){
    frame(2,"КАК ПРОВЕРЯЛИ",false)
    lines(["Разрешили писать","8:00 вместо 08:00"],171,91,101,ink,bold)
    lines(["Изменился разбор времени. Формат данных","для расчёта маршрута остался прежним."],427,42,55,ash)
    rect(70,607,940,237,ink,20)
    label("ВХОДНОЙ ФАЙЛ",111,646,25,mono,fog)
    label("A  →  Z",110,711,53,mono,paper)
    label("8:00",418,693,79,mono,orange)
    label("20 мин",954,717,44,medium,mint,230,"right")
    lines(["Если дать агентам весь код парсера,","правка изменит и их запросы. Здесь","хватило сигнатуры. Она описывает","типы входных и выходных данных."],905,42,54,ink)
    label("Проверяем сборку с полным кодом.",70,1161,42,bold,deep)
}
func page4(){
    frame(4,"ПРОВЕРКА КЕША",false)
    lines(["А если поменялось","правило пересадки?"],164,87,98,ink,bold)
    lines(["Вечером заложили на пересадку 15 минут","вместо 7. Сигнатура функции та же."],410,42,55,ash)
    rect(70,577,940,260,ink,18)
    label("18:12",114,626,57,bold,paper)
    label("18:23",964,626,57,bold,paper,240,"right")
    rect(310,664,459,5,orange)
    bullet(310,666,12,orange);bullet(769,666,12,orange)
    label("11 мин",540,597,38,bold,orange,225,"center")
    label("Прибытие",114,737,36,medium,fog)
    label("Отправление",964,737,36,medium,fog,380,"right")
    lines(["Старый код обещал прибытие в 18:27.","Теперь раньше 19:02 не доехать."],886,42,57,ink)
    lines(["Меняем только тест. Он ловит ошибку", "и останавливает выдачу библиотеки."],1056,42,57,deep,bold)
}
typealias Map=[String:Any]
let source=URL(fileURLWithPath:"evidence/depth/comparison.json")
let stats=try JSONSerialization.jsonObject(with: Data(contentsOf:source)) as! Map
let stages=stats["stages"] as! Map
let positions=["first","middle","last"]
func values(_ stage:String)->Map {return (stages[stage] as! Map)["paired"] as! Map}
func value(_ stage:String,_ arm:String,_ key:String)->CGFloat{
    let data=values(stage)[arm] as! Map
    return CGFloat((data[key] as! NSNumber).doubleValue)
}
func percent(_ stage:String,_ metric:String)->String{
    let delta=value(stage,"savings_pct",metric)
    return (delta < 0 ? "+" : "−")+String(format:"%.1f",abs(delta)).replacingOccurrences(of:".",with:",")+"%"
}
func dollars(_ x:CGFloat)->String{String(format:"$%.4f",x).replacingOccurrences(of:".",with:",")}
func avg(_ stage:String,_ arm:String)->CGFloat {value(stage,arm,"usd") / value(stage,arm,"n")}
func page3(){
    frame(3,"РЕЗУЛЬТАТЫ",true)
    lines(["Сколько стоили","четыре правки"],161,91,97,paper,bold)
    label("Средняя цена одной сборки по тарифу Terra",70,389,37,regular,fog)
    rect(71,484,35,25,orange,3);label("Полный код",131,472,34,medium,paper)
    rect(514,484,35,25,mint,3);label("Сигнатуры",573,472,34,medium,paper)
    let top=positions.flatMap{[avg($0,"full"),avg($0,"api")]}.max()!
    for (i,key) in positions.enumerated(){
        let y=CGFloat(566+i*191)
        let n=Int(value(key,"full","n"))
        label(["Начало","Середина","Конец"][i],70,y,40,bold,paper)
        label(n==1 ? "1 пара" : "2 пары",383,y+9,29,regular,fog)
        label(percent(key,"usd"),1010,y-3,46,bold,value(key,"savings_pct","usd")>0 ? mint:orange,280,"right")
        for (j,arm) in ["full","api"].enumerated(){
            let price=avg(key,arm)
            let yy=y+70+CGFloat(j*43)
            rect(70,yy,679*price/top,26,j==0 ? orange:mint,3)
            label(dollars(price),1010,yy-9,34,mono,paper,238,"right")
        }
    }
    label("Здесь учтены только пары с двумя успешными сборками.",70,1166,30,regular,fog)
}
func page5(){
    frame(5,"ВЫВОДЫ",false)
    lines(["Когда передавать","только сигнатуры"],165,92,98,ink,bold)
    for (i,copy) in [
        ["Модуль часто меняется","Чем больше модулей зависит от него,","тем больше работы можно сохранить."],
        ["Меняется само поведение","Обновите тесты зависимых функций.","Типы те же, а ответ может измениться."],
        ["Сравниваете расходы","В одном из 12 запусков проверка","сорвалась после ответов модели.","Его стоимость тоже вошла в отчёт."]
    ].enumerated(){
        let y=CGFloat(442+i*239)
        rect(70,y-26,940,2,slate)
        label("0\(i+1)",70,y+6,32,mono,fire)
        label(copy[0],162,y,44,bold,ink,840)
        lines(Array(copy.dropFirst()),y+69,38,48,ash,regular,162,844)
    }
    label("12 модулей    /    Python → Rust    /    4 потока",70,1174,30,bold,deep)
}

func draw(_ i:Int, _ ctx:CGContext, scale:CGFloat){
    ctx.saveGState()
    ctx.translateBy(x:0,y:h*scale);ctx.scaleBy(x:scale,y:-scale)
    NSGraphicsContext.saveGraphicsState()
    NSGraphicsContext.current=NSGraphicsContext(cgContext:ctx,flipped:true)
    switch i {case 1:page1(); case 2:page2(); case 3:page3(); case 4:page4(); default:page5()}
    NSGraphicsContext.restoreGraphicsState()
    ctx.restoreGState()
}
var box=CGRect(x:0,y:0,width:w/2,height:h/2)
let doc=CGContext(out.appendingPathComponent("RUST-IT-SKY.pdf") as CFURL, mediaBox:&box, nil)!
let rgb=CGColorSpace(name:CGColorSpace.sRGB)!
for i in 1...5{
    doc.beginPDFPage(nil); draw(i,doc,scale:0.5);doc.endPDFPage()
    for (size,path) in [(1.0,out.appendingPathComponent("cards")),(0.5,preview)] {
        let scale=CGFloat(size)
        let ctx=CGContext(data:nil,width:Int(w*scale),height:Int(h*scale),bitsPerComponent:8,bytesPerRow:0,space:rgb,bitmapInfo:CGImageAlphaInfo.premultipliedLast.rawValue)!
        draw(i,ctx,scale:scale)
        let url=path.appendingPathComponent("0\(i).png")
        let dest=CGImageDestinationCreateWithURL(url as CFURL,"public.png" as CFString,1,nil)!
        CGImageDestinationAddImage(dest,ctx.makeImage()!,nil)
        precondition(CGImageDestinationFinalize(dest))
    }
}
doc.closePDF()
