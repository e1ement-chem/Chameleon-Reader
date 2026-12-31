// The rail is an ordered view. Sorting never changes physical row indices,
// pagination, keyboard selection or a saved scene.
fn display_score(l: &model::Line) -> Option<f64> {
    diagnostics::exact(l)
        .filter(|_| !l.text().trim().is_empty())
        .map(|s| s.clamp(0., 1.))
}
fn frame_score(doc: &model::Document) -> Option<f64> {
    let mut weight = 0.;
    let mut sum = 0.;
    for l in &doc.lines {
        if l.review.reason == Some(chameleon::review::Reason::Artwork) {
            continue;
        }
        if let Some(score) = display_score(l) {
            let w = l.ink.area().max(1) as f64;
            weight += w;
            sum += w * score;
        }
    }
    (weight > 0.).then(|| sum / weight)
}
pub(crate) fn score_label(score: Option<f64>) -> String {
    match score {
        None => "—".into(),
        Some(x) if x >= 1. => "100%".into(),
        Some(x) if x >= 0.9995 => "99.9%+".into(),
        Some(x) => format!("{:.1}%", 100. * x),
    }
}
fn score_color(score: Option<f64>) -> Color32 {
    match score {
        None => palette().muted,
        Some(x) if x < 0.9 => palette().caution,
        Some(x) if x < 0.99 => palette().caution,
        _ => palette().accent,
    }
}
fn ordered_rows(a: &Editor) -> Vec<usize> {
    let mut items:Vec<_>=(0..a.doc.lines.len()).collect();
    if a.view.score_order != 0 {
        items.sort_by(|&i, &j| {
            match (
                display_score(&a.doc.lines[i]),
                display_score(&a.doc.lines[j]),
            ) {
                (Some(x), Some(y)) => {
                    if a.view.score_order == 1 {
                        x.total_cmp(&y)
                    } else {
                        y.total_cmp(&x)
                    }
                }
                (Some(_), None) => std::cmp::Ordering::Less,
                (None, Some(_)) => std::cmp::Ordering::Greater,
                _ => std::cmp::Ordering::Equal,
            }
        })
    }
    items
}
fn set_view(a: &mut Editor, mode: Mode) {
    a.selection = None;
    a.making_hole = false;
    a.view.end_selection();
    a.mode = mode;
    a.refresh()
}
fn controls(a: &mut Editor, ui: &mut Ui, r: Rect) {
    a.view.region_button=None;
    if stage::region_controls(a,ui,r){return}
    let x=r.left()+4.;
    let separate=r.height()>80.;
    let y=if separate{r.top()+23.}else{r.center().y};
    let tiny=r.width()<494.;
    let width=if tiny{42.}else{57.};
    let choices:&[(Mode,&str,&str)]=if a.plain_active{
        &[(Mode::Source,"原图","查看选区背景    1"),(Mode::Replace,"阅读","文字预览    3")]
    }else{
        &[(Mode::Source,"原图","查看原图    1"),(Mode::Proof,"重绘","重绘原文    2"),(Mode::Replace,"覆盖后","换文预览    3")]
    };
    let w=choices.len() as f32*width+19.;
    ui.painter().rect_filled(rect(x,y-19.,w,38.),9,palette().workspace);
    for (i,&(mode,caption,tip)) in choices.iter().enumerate(){
        if btn(ui,rect(x+3.+i as f32*width,y-16.,width+if i+1==choices.len(){12.}else{0.},32.),
            ("view",i),"",caption,if a.mode==mode{Kind::Active}else{Kind::Flat}).on_hover_text(tip).clicked(){
            set_view(a,mode)
        }
    }
    let mut left=if separate{x}else{x+w+8.};
    let tools=if a.plain_active{0}else{2};
    let slot=if separate{((r.width()-16.)*0.5).min(168.)}else if r.width()<648.{134.}else{150.};
    let button_y=if separate{r.top()+67.}else{y};
    for i in 0..tools{
        let (glyph,caption,hint)=if i==0{("addbox","手动分区（更准确）","在原图上划出多个替换区域，再重新识别")}else{("hole","选择保留原图区域","在需要保留原样的位置拖框，例如图标或图片。右键删除保留区")};
        let b=rect(left,button_y-17.,slot,34.);
        if i==0{a.view.region_button=Some(b)}
        let picked=i==1 && a.making_hole;
        if btn(ui,b,("region-tool",i),if slot>=148.{glyph}else{""},caption,if picked{Kind::Main}else if i==1{Kind::Tint}else{Kind::Plain}).on_hover_text(hint).clicked(){
            if i==0{stage::begin_regions(a)}
            else if picked {stage::cancel(a)}
            else{stage::begin_box(a,true,false)}
        }
        left+=slot+if tiny{3.}else{6.};
    }
    let end = r.right() - 2.;
    let zoom_width = if tiny { 98. } else { 120. };
    let base = end - zoom_width;
    let gap = 32.;
    let step = 32.;
    if !a.plain_active && base - (if separate{x+w}else{left}) >= 70. {
        for (i, key, tip) in [(0, "undo", "撤销    Ctrl+Z"), (1, "redo", "重做    Ctrl+Y")] {
            let box_r = rect(base - 6. - gap * (2 - i) as f32, y - 16., gap, 32.);
            if stage::available(a, i == 1) {
                if btn(ui, box_r, key, key, "", Kind::Flat)
                    .on_hover_text(tip)
                    .clicked()
                {
                    stage::history(a, i == 1)
                }
            } else {
                pict(ui, box_r.center(), key, Color32::from_rgb(169, 180, 184))
            }
        }
    }
    let actual = a
        .view
        .last_bounds
        .map_or(1., |(_, scale)| scale * ui.ctx().pixels_per_point());
    let text = if a.view.zoom == 0. {
        "适应".to_string()
    } else {
        format!("{:.0}%", actual * 100.)
    };
    if btn(
        ui,
        rect(base, y - 16., step, 32.),
        "minus",
        "minus",
        "",
        Kind::Flat,
    )
    .on_hover_text("缩小")
    .clicked()
    {
        stage::zoom_step(a, actual, 0.8)
    }
    if btn(
        ui,
        rect(base + step, y - 16., zoom_width - 2. * step, 32.),
        "scale-now",
        "",
        &text,
        Kind::Flat,
    )
    .on_hover_text("实际像素 / 适应画布")
    .clicked()
    {
        stage::fit(a)
    }
    if btn(
        ui,
        rect(end - step, y - 16., step, 32.),
        "plus",
        "plus",
        "",
        Kind::Flat,
    )
    .on_hover_text("放大")
    .clicked()
    {
        stage::zoom_step(a, actual, 1.25)
    }
}

fn metrics(a:&mut Editor,ui:&mut Ui,area:Rect) {
    let score=frame_score(&a.doc);
    let stats=a.refill.stats;
    let rate=stats.rate();
    let value=rate.map_or_else(||"—".to_owned(),|p| if p>0. && p<0.00005 {"<0.01%".to_owned()}else{format!("{:.2}%",p*100.)});
    let c=palette();
    let w=area.width()*0.5;
    for (i,caption,num)in [(0,"匹配度",score_label(score)),(1,"重绘差异率",value)]{
        let b=rect(area.left()+w*i as f32,area.center().y-25.,w,50.);
        let response=ui.interact(b,ui.id().with(("stats",i)),Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
        let mark=i==1&&a.mode==Mode::Diff;
        if mark||response.hovered(){ui.painter().rect_filled(b.shrink(1.),7,if mark{c.tint}else{c.hover});}
        let col=if i==0{score_color(score)}else if rate.is_some_and(|v|v>=0.1){c.caution}else{c.text};
        label(ui,b.center()-vec2(0.,11.),MID,caption,reg(12.),c.muted);
        label(ui,b.center()+vec2(0.,9.),MID,num,bold(if w<83.{15.}else{18.}),col);
        let tip=if i==0{"原文字形匹配度 · 查看逐行诊断".into()}else if rate.is_some(){
            format!("原文回填后，{} 个笔画像素中 {} 个不同。点击{}。",stats.ink,stats.changed,if mark{"返回覆盖效果"}else{"标红差异"})
        }else{"没有可测量的覆盖文字".into()};
        if response.on_hover_text(tip).clicked(){
            a.reclaim_reader();
            if i==0 {a.view.trace_line=if a.view.selected{Some(a.index)}else{diagnostics::lowest(&a.doc)};a.dialog=Dialog::Diagnostics;}
            else if rate.is_some(){set_view(a,if mark{Mode::Replace}else{Mode::Diff});}
        }
    }
}
fn jump(a: &mut Editor, i: usize) {
    if i >= a.doc.lines.len() {
        return;
    }
    a.select_line(i);
    if a.view
        .on_screen
        .get(i)
        .zip(a.view.view_rect)
        .is_none_or(|(b, field)| !field.shrink(8.).contains_rect(*b))
    {
        a.view.focus_line = true
    }
}
#[path = "row_tools.rs"]
mod row_tools;
use row_tools::rail;
