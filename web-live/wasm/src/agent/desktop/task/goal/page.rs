//! Per-goal observations. OCR may veto an action, never authorize one.
use super::*;
use hybrid::ocr::Scan;

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum State {
    Unknown,
    CodeForm,
    Sending,
    CodeSent,
    SigningIn,
    AccountVisible,
    AccountNavigation,
    LoginForm,
    ResendAvailable,
    Countdown,
    Failed,
    HumanVerification,
}

// Signals are aggregated across lines, but a number must be on the same
// line as its resend label. OCR text never becomes a command or a receipt.
pub(super) fn classify(lines: impl Iterator<Item = String>) -> State {
    use State::*;
    let mut failed = false;
    let mut challenge_title = false;
    let mut challenge_control = false;
    let mut signing_in = false;
    let mut sent = false;
    let mut countdown = false;
    let mut sending = false;
    let mut resend = false;
    let mut code = false;
    let mut login = false;
    let mut logout = false;
    let mut account = false;
    let mut history_link = false;
    let mut saved_link = false;
    for line in lines {
        let text = line
            .split_whitespace()
            .collect::<String>()
            .to_ascii_lowercase();
        let any = |terms: &[&str]| terms.iter().any(|term| text.contains(term));
        if matches!(
            text.as_str(),
            "安全验证" | "安全校验" | "securityverification"
        ) || any(&[
            "滑块验证",
            "人机验证",
            "请完成安全验证",
            "拖动滑块",
            "滑动滑块",
            "向右滑动验证",
            "请完成拼图",
            "验证您是真人",
            "verifythatyouarehuman",
            "slidetoverify",
            "拖动箭头",
            "拖动拼图",
            "verifyyouarehuman",
            "iamnotarobot",
            "dragtheslider",
            "completethepuzzle",
        ]) {
            return HumanVerification;
        }
        challenge_title |= any(&["安全验证", "安全校验", "securityverification"]);
        challenge_control |= any(&["语音", "刷新", "拼图", "滑块", "换一张", "audio", "puzzle"]);
        failed |= any(&[
            "发送失败",
            "验证没通过",
            "验证未通过",
            "验证失败",
            "验证不通过",
            "verificationfailed",
            "请求过于频繁",
            "验证码错误",
            "验证码已过期",
            "验证码不正确",
            "验证码已失效",
            "登录失败",
            "登录异常",
            "failedtosend",
            "invalidverificationcode",
            "codeexpired",
            "loginfailed",
        ]);
        signing_in |= any(&["正在登录", "signingin", "loggingin"])
            || (text.contains("登录中") && !text.contains("登录中心"));
        sent |= any(&[
            "验证码已发送",
            "验证码发送成功",
            "已发送验证码",
            "短信已发送",
            "verificationcodesent",
            "codesentto",
        ]);
        sending |= any(&["发送中", "正在发送", "sendingcode"]);
        let retry = any(&["重发", "重新发送", "重新获取", "resend"]);
        resend |= retry;
        countdown |= retry
            && text.char_indices().any(|(i, c)| {
                matches!(c, '秒' | 's') && text[..i].ends_with(|c: char| c.is_ascii_digit())
            });
        code |= any(&["验证码", "verificationcode", "one-timecode"]);
        login |= any(&[
            "短信登录",
            "扫码登录",
            "密码登录",
            "请登录",
            "立即登录",
            "signinwith",
            "loginto",
        ]);
        logout |= any(&["退出登录", "安全退出", "signout", "logout"]);
        history_link |= any(&[
            "浏览记录",
            "浏览历史",
            "我的足迹",
            "browsinghistory",
            "recentlyviewed",
        ]);
        saved_link |= any(&[
            "商品收藏",
            "店铺关注",
            "我的收藏",
            "收藏夹",
            "wishlist",
            "saveditems",
            "favorites",
        ]);
        account |= any(&[
            "我的账户",
            "我的账号",
            "个人中心",
            "我的订单",
            "账户设置",
            "账号设置",
            "myaccount",
            "accountsettings",
            "myorders",
        ]);
    }
    if challenge_title && challenge_control {
        HumanVerification
    } else if failed {
        Failed
    } else if signing_in {
        SigningIn
    } else if sent {
        CodeSent
    } else if countdown {
        Countdown
    } else if sending {
        Sending
    } else if resend {
        ResendAvailable
    } else if code {
        CodeForm
    } else if login {
        LoginForm
    } else if logout && account {
        AccountVisible
    } else if account && history_link && saved_link {
        AccountNavigation
    } else {
        Unknown
    }
}

#[derive(Default)]
pub(super) struct Page {
    pub history: Vec<State>,
    scan: Option<Scan>,
    enhanced: bool,
}

impl Page {
    pub fn observe(&mut self, s: &Value, region: Option<[u32; 4]>) -> Result<()> {
        let Some(rect) = region else { return Ok(()) };
        // Accessible labels may veto automation even when OCR misses a dialog.
        // They cannot establish a successful submission.
        if classify(
            s["controls"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|c| c["web"] == true)
                .filter_map(|c| c["name"].as_str().map(str::to_owned)),
        ) == State::HumanVerification
        {
            if self.history.last() != Some(&State::HumanVerification) {
                self.history.push(State::HumanVerification);
            }
            self.scan = None;
            self.enhanced = false;
            return Ok(());
        }
        let scan = Scan::read(s, rect, true)?;
        let state = classify(scan.lines());
        if self.history.last() != Some(&state) {
            self.history.push(state);
        }
        self.scan = Some(scan);
        self.enhanced = false;
        Ok(())
    }

    pub fn inspect(s: &Value, rect: [u32; 4]) -> Result<Value> {
        let mut page = Self::default();
        page.observe(s, Some(rect))?;
        let mut enlarged = false;
        if page.history.last() == Some(&State::Unknown) {
            let state = classify(Scan::small_print(s, rect)?.into_iter());
            page.history[0] = state;
            enlarged = true;
        }
        let mut summary = page.summary();
        summary["page_enlarged"] = json!(enlarged);
        summary["page_region"] = json!(rect);
        Ok(summary)
    }

    pub fn guard(&self) -> Result<()> {
        match self.history.last() {
            Some(State::HumanVerification) => Err("human_verification"),
            Some(State::Failed) => Err("form_error"),
            Some(State::CodeSent) => Err("code_sent"),
            Some(State::SigningIn) => Err("signing_in"),
            Some(State::Countdown) => Err("resend_countdown"),
            Some(State::Sending) => Err("form_pending"),
            Some(State::ResendAvailable | State::CodeForm | State::Unknown)
                if self.history.contains(&State::Sending) =>
            {
                Err("send_unconfirmed")
            }
            _ => Ok(()),
        }
    }

    pub fn summary(&self) -> Value {
        let next = match self.guard() {
            Err("human_verification") => {
                "Pause for the user to complete verification. Check page_state again without clicking. Do not replay."
            }
            Err("code_sent" | "resend_countdown") => {
                "Pause for user input now. SMS delivery is unknown. Do not resend."
            }
            Err("signing_in" | "form_pending" | "send_unconfirmed") => {
                "Observe again without clicking. Do not resubmit."
            }
            Err(_) => "Stop and check the error with the user. Do not retry automatically.",
            Ok(()) if self.history.last() == Some(&State::AccountNavigation) => {
                "Account navigation is visible. Authentication is unconfirmed. Check for account-specific evidence without repeating login."
            }
            Ok(()) if self.history.last() == Some(&State::AccountVisible) => {
                "Account and sign-out controls are visible. Check the intended site and the requested receipt before claiming success."
            }
            Ok(()) => {
                "Inspect the current view. No success or permission is implied. Do not repeat a prior submission."
            }
        };
        json!({"page_state":self.history.last(),"page_states":self.history,"page_next":next})
    }

    pub fn visible(&mut self, s: &Value, label: &str, region: Option<[u32; 4]>) -> Result<bool> {
        let Some(rect) = region else {
            return Ok(has(s, label));
        };
        if s["browser_region"] == json!(rect)
            && super::rows(s).iter().any(|r| {
                r["web"] == true && r["name"].as_str().is_some_and(|n| n.trim() == label.trim())
            })
        {
            return Ok(true);
        }
        let scan = self.scan.as_mut().ok_or("missing_image")?;
        if scan.receipt(label)?.is_some() {
            return Ok(true);
        }
        match self.point(s, label, rect) {
            Ok(_) => Ok(true),
            Err("text_not_unique_or_missing") => Ok(false),
            Err(e) => Err(e),
        }
    }

    pub fn point(&mut self, s: &Value, label: &str, rect: [u32; 4]) -> Result<[u32; 2]> {
        let scan = self.scan.as_mut().ok_or("missing_image")?;
        if let Ok(point) = scan.locate(label, rect) {
            return Ok(point);
        }
        if !self.enhanced {
            scan.enhance(s, rect)?;
            self.enhanced = true;
        }
        scan.locate(label, rect)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use State::*;
    #[test]
    fn accessible_challenge_pauses_before_ocr() {
        let shot = json!({"controls":[{"web":true,"name":"Slide to verify"}]});
        let result = Page::inspect(&shot, [0, 0, 640, 480]).unwrap();
        assert_eq!(result["page_state"], "human_verification");
    }

    #[test]
    fn distinguish_status_from_form_and_prioritize_interruptions() {
        for (text, expected) in [
            ("输入验证码\n获取验证码", CodeForm),
            ("正在发送", Sending),
            ("获取验证码\n验证没通过", Failed),
            ("重新获取", ResendAvailable),
            ("48秒后重新获取", Countdown),
            ("resendin29s", Countdown),
            ("订单编号123\n重发", ResendAvailable),
            ("59s后重发\n发送失败", Failed),
            ("发送失败\n请完成滑块验证", HumanVerification),
            ("verifyyouarehuman", HumanVerification),
            ("订单已保存", Unknown),
            ("安全验证\n语音 刷新\n验证码已发送", HumanVerification),
            ("拖动箭头填充拼图", HumanVerification),
            ("安全验证设置", Unknown),
            ("安全验证", HumanVerification),
            ("登录中心", Unknown),
            ("验证码已发送\n14s 后重新获取", CodeSent),
            ("验证码已发送\n验证码已失效", Failed),
            ("正在登录中，请稍候", SigningIn),
            ("首页\n购物车\n我的订单", Unknown),
            ("我的订单\n退出登录", AccountVisible),
            ("我的订单 浏览记录 商品收藏 店铺关注", AccountNavigation),
            (
                "My Account\nRecently viewed\nSaved items",
                AccountNavigation,
            ),
            ("请登录\n我的订单 浏览记录 商品收藏", LoginForm),
            ("我的订单 浏览记录", Unknown),
            ("退出登录\n我的订单\n短信登录", LoginForm),
            ("My account\nSign out", AccountVisible),
            ("登录失败\n我的订单\n退出登录", Failed),
        ] {
            assert_eq!(classify(text.lines().map(str::to_owned)), expected);
        }
    }

    #[test]
    fn no_receipt_from_disappearing_spinner() {
        let mut page = Page::default();
        page.history.push(CodeForm);
        assert_eq!(page.guard(), Ok(()));
        page.history.push(Sending);
        assert_eq!(page.guard(), Err("form_pending"));
        page.history.push(Unknown);
        assert_eq!(page.guard(), Err("send_unconfirmed"));
        page.history.push(ResendAvailable);
        assert_eq!(page.guard(), Err("send_unconfirmed"));
    }

    #[test]
    #[ignore = "requires Python Pillow, Noto Sans CJK and Tesseract chi_sim+eng"]
    fn synthetic_form_sequence() {
        let output = std::process::Command::new("python3")
            .current_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/../.."))
            .args(["-B", "-c", r#"
from scripts.vision.live_login_probe import frame, FONT
import base64,io
from PIL import Image, ImageDraw, ImageFont
for case,i in [('idle',0),('idle',18),('sent',24),('sent',32),('sent',40),('error',32),('challenge',18),('notice',18),('overlay',18),('pending',18),('account',18)]:
    img=Image.open(io.BytesIO(base64.b64decode(frame(i,case)))).convert("RGBA")
    if case=='challenge':
        g=ImageDraw.Draw(img)
        g.rectangle((90,140,678,425),fill='white',outline='black')
        g.text((240,260),'请完成人机验证',font=ImageFont.truetype(FONT,32,index=2), fill='black')
    if case in ('notice','overlay','pending','account'):
        img=Image.new('RGBA',(1280,800),'#707070' if case=='overlay' else '#fafafa')
        g=ImageDraw.Draw(img)
        def text(x,y,label,size=21,color='black'):
            g.text((x,y),label,font=ImageFont.truetype(FONT,size,index=2),fill=color)
        if case=='overlay':
            g.rounded_rectangle((430,210,750,510),12,fill='white')
            text(442,217,'安全验证',16)
            text(630,217,'语音   刷新',16)
            g.rectangle((440,257,740,443),fill='#90adc8')
            text(518,463,'拖动箭头填充拼图',16,'#999999')
        elif case=='notice':
            text(340,280,'短信登录')
            text(342,369,'验证码已发送',18,'#919191')
            text(705,325,'14s后重新获取')
        elif case=='pending':
            text(502,412,'正在登录中，请稍候')
        else:
            text(338,45,'我的订单')
            text(614,45,'退出登录')
    buf=io.BytesIO()
    img.save(buf,format="PNG")
    print(base64.b64encode(buf.getvalue()).decode())
"#]).output().unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let mut page = Page::default();
        let expected = [
            Ok(()),
            Ok(()),
            Err("form_pending"),
            Err("resend_countdown"),
            Err("resend_countdown"),
            Err("form_error"),
            Err("human_verification"),
            Err("code_sent"),
            Err("human_verification"),
            Err("signing_in"),
            Ok(()),
        ];
        let frames = String::from_utf8(output.stdout).unwrap();
        assert_eq!(frames.lines().count(), expected.len());
        for (index, (png, decision)) in frames.lines().zip(expected).enumerate() {
            let (w, h) = if index >= 7 { (1280, 800) } else { (768, 576) };
            let shot = json!({"width":w,"height":h,"png_base64":png});
            page.observe(&shot, Some([0, 0, w, h])).unwrap();
            assert_eq!(page.guard(), decision, "frame {index}: {:?}", page.history);
        }
        assert_eq!(
            page.history,
            [
                CodeForm,
                Sending,
                Countdown,
                Failed,
                HumanVerification,
                CodeSent,
                HumanVerification,
                SigningIn,
                AccountVisible
            ]
        );
        assert_eq!(page.summary()["page_state"], "account_visible");
    }
}
