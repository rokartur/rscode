use super::*;
use rscode_agent::{code_tokens::{tokens,Kind},markdown_blocks::{parse,Block}};

fn inline(s:&str,c:AgentsColors)->gpui::StyledText {
    use rscode_agent::inline_markup::{inline,Style};
    let (text,styles)=inline(s);
    gpui::StyledText::new(text).with_highlights(styles.into_iter().map(move |(range,style)| {
        let mut h=gpui::HighlightStyle::default();
        match style {Style::Bold=>h.font_weight=Some(FontWeight::BOLD),Style::Code=>h.background_color=Some(c.hover.into())}
        (range,h)
    }))
}

pub(super) fn render(text:String,c:AgentsColors,message:usize)->Div {
    let mut body=div().flex().flex_col().min_w_0().gap(px(6.)).text_size(px(TRANSCRIPT_SIZE)).line_height(px(TRANSCRIPT_LINE)).whitespace_normal();
    for (position,block) in parse(&text).into_iter().enumerate() {
        let item=match block {
            Block::Heading(s)=>div().font_weight(FontWeight::SEMIBOLD).text_size(px(16.)).child(inline(&s,c)),
            Block::Quote(s)=>div().pl(px(10.)).border_l_2().border_color(c.primary_bg).text_color(c.description).child(inline(&s,c)),
            Block::Bullet(s)=>div().pl(px(6.)).flex().gap(px(7.)).child("•").child(div().min_w_0().flex_1().child(inline(&s,c))),
            Block::Text(s)=>div().child(inline(&s,c)),
            Block::Code(lang,code)=>{
                let mut offset=0;
                let mut highlights=Vec::new();
                for line in code.lines() {
                    if code.len()>64000 {break;}
                    for (kind,part) in tokens(line,&lang) {
                        let start=offset;
                        offset+=part.len();
                        let color=match kind {Kind::Plain=>continue, Kind::Keyword=>gpui::rgb(0x92baff),Kind::Literal=>gpui::rgb(0xf0b18d),Kind::Comment=>gpui::rgb(0x94b58a),Kind::Number=>gpui::rgb(0xb7d6af)};
                        highlights.push((start..offset,gpui::HighlightStyle{color:Some(color.into()),..Default::default()}));
                    }
                    offset+=1;
                }
                let source=code.clone();
                let header=div().flex().justify_between().items_center().text_size(px(11.)).text_color(gpui::rgb(0xaab4c4)).child(lang)
                    .child(div().id(gpui::SharedString::from(format!("copy-code-{message}-{position}"))).role(Role::Button).cursor_pointer().px(px(6.)).rounded(px(4.)).hover(|d|d.bg(gpui::rgb(0x353a45))).child("Copy").on_click(move|_,_,cx|cx.write_to_clipboard(gpui::ClipboardItem::new_string(source.clone()))));
                div().rounded(px(SURFACE_RADIUS)).border_1().border_color(c.stroke()).bg(gpui::rgb(0x191c22)).text_size(px(13.)).line_height(px(20.)).text_color(gpui::rgb(0xe4e8ef)).p(px(10.)).flex().flex_col().gap(px(4.)).child(header).child(div().font_family("monospace").child(gpui::StyledText::new(code).with_highlights(highlights)))
            }
        };
        body=body.child(item);
    }
    body
}
