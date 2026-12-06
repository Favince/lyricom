//! Calls into `LyricomActivity` (android/java) for the clipboard, the file picker and the gallery.

use jni::objects::{JObject, JString};
use jni::{Env, JValue, JavaVM, jni_sig, jni_str};
use std::path::PathBuf;
use winit::platform::android::activity::AndroidApp;

#[derive(Clone)]
pub struct Bridge {
    app: AndroidApp,
}

impl Bridge {
    pub fn new(app: AndroidApp) -> Bridge {
        Bridge { app }
    }

    /// Runs `f` with the JNI environment of this thread and the activity object.
    fn with<T>(&self, f: impl FnOnce(&mut Env, &JObject) -> jni::errors::Result<T>) -> Result<T, String> {
        // SAFETY: both pointers come from android-activity and stay valid for the app's lifetime.
        let vm = unsafe { JavaVM::from_raw(self.app.vm_as_ptr() as *mut jni::sys::JavaVM) };
        vm.attach_current_thread(|env| {
            let activity = unsafe { JObject::from_raw(env, self.app.activity_as_ptr() as jni::sys::jobject) };
            f(env, &activity)
        })
        .map_err(|e: jni::errors::Error| e.to_string())
    }

    fn string(env: &mut Env, obj: JObject) -> jni::errors::Result<Option<String>> {
        if obj.is_null() {
            return Ok(None);
        }
        let s = env.cast_local::<JString>(obj)?;
        Ok(Some(s.try_to_string(env)?))
    }

    /// Text currently on the Android clipboard.
    pub fn paste(&self) -> Result<String, String> {
        self.with(|env, act| {
            let v = env.call_method(act, jni_str!("pasteText"), jni_sig!("()Ljava/lang/String;"), &[])?.l()?;
            Ok(Self::string(env, v)?.unwrap_or_default())
        })
    }

    pub fn copy(&self, text: &str) -> Result<(), String> {
        self.with(|env, act| {
            let s = env.new_string(text)?;
            env.call_method(act, jni_str!("copyText"), jni_sig!("(Ljava/lang/String;)V"), &[JValue::Object(&s)])?;
            Ok(())
        })
    }

    /// Opens the system file picker; poll `take_picked` for the result.
    pub fn pick_files(&self, mime: &str, multiple: bool) -> Result<(), String> {
        self.with(|env, act| {
            let m = env.new_string(mime)?;
            env.call_method(act, jni_str!("pickFiles"), jni_sig!("(Ljava/lang/String;Z)V"), &[JValue::Object(&m), JValue::Bool(multiple)])?;
            Ok(())
        })
    }

    /// `None` while the picker is open; then the copied files (empty when cancelled).
    pub fn take_picked(&self) -> Result<Option<Vec<PathBuf>>, String> {
        self.with(|env, act| {
            let v = env.call_method(act, jni_str!("takePicked"), jni_sig!("()Ljava/lang/String;"), &[])?.l()?;
            Ok(Self::string(env, v)?.map(|s| s.lines().filter(|l| !l.is_empty()).map(PathBuf::from).collect()))
        })
    }

    /// Copies a finished file into the gallery and returns its content:// URI.
    pub fn save_to_gallery(&self, path: &std::path::Path, mime: &str, name: &str) -> Result<String, String> {
        let out = self.with(|env, act| {
            let (p, m, n) = (env.new_string(path.to_string_lossy())?, env.new_string(mime)?, env.new_string(name)?);
            let v = env
                .call_method(
                    act,
                    jni_str!("saveToGallery"),
                    jni_sig!("(Ljava/lang/String;Ljava/lang/String;Ljava/lang/String;)Ljava/lang/String;"),
                    &[JValue::Object(&p), JValue::Object(&m), JValue::Object(&n)],
                )?
                .l()?;
            Ok(Self::string(env, v)?.unwrap_or_default())
        })?;
        match out.strip_prefix("ERR:") {
            Some(e) => Err(e.to_string()),
            None => Ok(out),
        }
    }

    /// Copies a file into Downloads/Lyricom and returns its content:// URI.
    pub fn save_to_downloads(&self, path: &std::path::Path, mime: &str, name: &str) -> Result<String, String> {
        let out = self.with(|env, act| {
            let (p, m, n) = (env.new_string(path.to_string_lossy())?, env.new_string(mime)?, env.new_string(name)?);
            let v = env
                .call_method(
                    act,
                    jni_str!("saveToDownloads"),
                    jni_sig!("(Ljava/lang/String;Ljava/lang/String;Ljava/lang/String;)Ljava/lang/String;"),
                    &[JValue::Object(&p), JValue::Object(&m), JValue::Object(&n)],
                )?
                .l()?;
            Ok(Self::string(env, v)?.unwrap_or_default())
        })?;
        match out.strip_prefix("ERR:") {
            Some(e) => Err(e.to_string()),
            None => Ok(out),
        }
    }

    /// Opens the share sheet (TikTok, WhatsApp, ...) for a gallery URI.
    pub fn share(&self, uri: &str, mime: &str) -> Result<(), String> {
        self.with(|env, act| {
            let (u, m) = (env.new_string(uri)?, env.new_string(mime)?);
            env.call_method(
                act,
                jni_str!("shareUri"),
                jni_sig!("(Ljava/lang/String;Ljava/lang/String;)V"),
                &[JValue::Object(&u), JValue::Object(&m)],
            )?;
            Ok(())
        })
    }

    /// What the status bar, navigation bar and soft keyboard cover, in pixels:
    /// [left, top, right, bottom, keyboard].
    pub fn insets(&self) -> Result<[f32; 5], String> {
        let s = self.with(|env, act| {
            let v = env.call_method(act, jni_str!("insets"), jni_sig!("()Ljava/lang/String;"), &[])?.l()?;
            Ok(Self::string(env, v)?.unwrap_or_default())
        })?;
        let mut out = [0.0; 5];
        for (o, part) in out.iter_mut().zip(s.split(',')) {
            *o = part.trim().parse().unwrap_or(0.0);
        }
        Ok(out)
    }

    /// Sends the app to the background, like Home.
    pub fn move_to_back(&self) -> Result<(), String> {
        self.with(|env, act| {
            env.call_method(act, jni_str!("moveTaskToBack"), jni_sig!("(Z)Z"), &[JValue::Bool(true)])?;
            Ok(())
        })
    }

    /// The app's private storage folder.
    pub fn files_dir(&self) -> Option<PathBuf> {
        self.app.internal_data_path()
    }
}
