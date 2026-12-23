//! Checks a password through PAM. No rights are needed for that: `pam_unix` starts its own
//! small helper, which checks the password of the person who asks and of nobody else.

use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::ptr;

const SUCCESS: c_int = 0;
const BUFFER_ERROR: c_int = 5;
const CONVERSATION_ERROR: c_int = 19;
/// More than any module sends at once.
const MAX_MESSAGES: c_int = 32;

#[derive(Clone, Debug, PartialEq)]
pub enum Question {
    Secret(String),
    Visible(String),
    /// Text that needs no answer.
    Note(String),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Verdict {
    Right,
    Wrong,
    /// PAM has not even asked, so trying again at once would be of no use.
    Broken,
}

#[repr(C)]
struct Message {
    style: c_int,
    text: *const c_char,
}

#[repr(C)]
struct Response {
    text: *mut c_char,
    code: c_int,
}

#[repr(C)]
struct Conversation {
    talk: unsafe extern "C" fn(
        c_int,
        *const *const Message,
        *mut *mut Response,
        *mut c_void,
    ) -> c_int,
    data: *mut c_void,
}

unsafe extern "C" {
    fn pam_start(
        service: *const c_char,
        user: *const c_char,
        conversation: *const Conversation,
        handle: *mut *mut c_void,
    ) -> c_int;
    fn pam_authenticate(handle: *mut c_void, flags: c_int) -> c_int;
    fn pam_end(handle: *mut c_void, status: c_int) -> c_int;
}

struct Talk<'a> {
    ask: &'a mut dyn FnMut(Question) -> Option<String>,
    asked: bool,
}

/// `ask` answers the questions of the modules; `None` gives up. Blocks, also for the two
/// seconds PAM waits after a wrong password.
pub fn check(
    service: &CStr,
    user: &CStr,
    ask: &mut dyn FnMut(Question) -> Option<String>,
) -> Verdict {
    let mut talk = Talk { ask, asked: false };
    let conversation = Conversation { talk: converse, data: (&raw mut talk).cast() };
    let mut handle = ptr::null_mut();
    // SAFETY: the strings and `conversation`, with what it points to, live until `pam_end`.
    let status = unsafe {
        let started = pam_start(service.as_ptr(), user.as_ptr(), &conversation, &mut handle);
        if started != SUCCESS || handle.is_null() {
            return Verdict::Broken;
        }
        let status = pam_authenticate(handle, 0);
        pam_end(handle, status);
        status
    };
    match status {
        SUCCESS => Verdict::Right,
        _ if talk.asked => Verdict::Wrong,
        _ => Verdict::Broken,
    }
}

/// PAM frees the answers with `free`, so they have to come from the C library.
unsafe extern "C" fn converse(
    count: c_int,
    messages: *const *const Message,
    responses: *mut *mut Response,
    data: *mut c_void,
) -> c_int {
    if !(1..=MAX_MESSAGES).contains(&count) || messages.is_null() || responses.is_null() {
        return CONVERSATION_ERROR;
    }
    // SAFETY: `data` is the `Talk` in `check`, which waits for us; PAM hands over `count`
    // messages and takes the array in `responses`. `calloc` leaves empty answers behind.
    unsafe {
        let talk = &mut *data.cast::<Talk>();
        let count = count as usize;
        let answers = libc::calloc(count, size_of::<Response>()).cast::<Response>();
        if answers.is_null() {
            return BUFFER_ERROR;
        }
        for i in 0..count {
            let message = &**messages.add(i);
            let text = match message.text.is_null() {
                true => String::new(),
                false => CStr::from_ptr(message.text).to_string_lossy().into_owned(),
            };
            let question = match message.style {
                1 => Question::Secret(text),
                2 => Question::Visible(text),
                _ => {
                    (talk.ask)(Question::Note(text));
                    continue;
                }
            };
            talk.asked = true;
            let answer = (talk.ask)(question).and_then(|answer| CString::new(answer).ok());
            let copy = match &answer {
                Some(answer) => libc::strdup(answer.as_ptr()),
                None => ptr::null_mut(),
            };
            if let Some(answer) = answer {
                overwrite(answer.into_bytes());
            }
            if copy.is_null() {
                for j in 0..i {
                    let text = (*answers.add(j)).text;
                    if !text.is_null() {
                        ptr::write_bytes(text, 0, libc::strlen(text));
                        libc::free(text.cast());
                    }
                }
                libc::free(answers.cast());
                return CONVERSATION_ERROR;
            }
            (*answers.add(i)).text = copy;
        }
        *responses = answers;
    }
    SUCCESS
}

pub fn overwrite(mut secret: Vec<u8>) {
    secret.fill(0);
    std::hint::black_box(&secret);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn talk(styles: &[c_int], answers: &[Option<&str>]) -> (c_int, Vec<Question>, Vec<String>) {
        let texts: Vec<CString> =
            (0..styles.len()).map(|i| CString::new(format!("q{i}")).unwrap()).collect();
        let messages: Vec<Message> = styles
            .iter()
            .zip(&texts)
            .map(|(style, text)| Message { style: *style, text: text.as_ptr() })
            .collect();
        let pointers: Vec<*const Message> = messages.iter().map(|m| &raw const *m).collect();
        let mut asked = Vec::new();
        let mut left = answers.iter();
        let mut ask = |question: Question| {
            asked.push(question.clone());
            match question {
                Question::Note(_) => None,
                _ => left.next().unwrap().map(String::from),
            }
        };
        let mut talk = Talk { ask: &mut ask, asked: false };
        let mut responses = ptr::null_mut();
        // SAFETY: the same as PAM does.
        let (status, given) = unsafe {
            let status = converse(
                styles.len() as c_int,
                pointers.as_ptr(),
                &mut responses,
                (&raw mut talk).cast(),
            );
            let mut given = Vec::new();
            if !responses.is_null() {
                for i in 0..styles.len() {
                    let text = (*responses.add(i)).text;
                    if !text.is_null() {
                        given.push(CStr::from_ptr(text).to_str().unwrap().to_string());
                        libc::free(text.cast());
                    }
                }
                libc::free(responses.cast());
            }
            (status, given)
        };
        (status, asked, given)
    }

    #[test]
    fn answers_reach_pam() {
        let (status, asked, given) = talk(&[4, 1, 2], &[Some("geheim ü"), Some("123")]);
        assert_eq!(status, SUCCESS);
        assert_eq!(given, ["geheim ü", "123"]);
        assert_eq!(
            asked,
            [
                Question::Note("q0".into()),
                Question::Secret("q1".into()),
                Question::Visible("q2".into())
            ]
        );
    }

    #[test]
    fn no_answer_is_an_error() {
        assert_eq!(talk(&[1, 1], &[Some("a"), None]).0, CONVERSATION_ERROR);
        assert_eq!(talk(&[1], &[Some("a\0b")]).0, CONVERSATION_ERROR);
        assert_eq!(talk(&[], &[]).0, CONVERSATION_ERROR);
    }

    #[test]
    fn nobody_gets_in_by_accident() {
        // Neither the account nor the service exist.
        let verdict = check(c"rde-lock-test", c"nobody-of-this-name", &mut |_| Some("x".into()));
        assert_ne!(verdict, Verdict::Right);
    }
}
