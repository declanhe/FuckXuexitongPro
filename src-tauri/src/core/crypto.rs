//! 加密工具 —— 对应 chaoxing 的 `api/cipher.py` 与 `api/base.py::get_enc`。
//!
//! - [`aes_encrypt_cx`]: 登录账号/密码的 AES-128-CBC 加密（key == iv）
//! - [`video_enc`]:      视频心跳上报的 enc（MD5）

use aes::cipher::{block_padding::Pkcs7, BlockDecryptMut, BlockEncryptMut, KeyIvInit};
use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine as _;
use md5::{Digest, Md5};

use super::error::{Result, CxError};

/// 登录加密的固定 key/iv（api/config.py::GlobalConst.AESKey）
pub const CX_AES_KEY: &[u8; 16] = b"u2oh6Vu^HWe4_AES";

/// 心跳 enc 的固定盐（api/base.py::get_enc 硬编码）
pub const ENC_SALT: &str = "d_yHJ!$pdA~5";

type AesCbcEnc = cbc::Encryptor<aes::Aes128>;
type AesCbcDec = cbc::Decryptor<aes::Aes128>;

/// AES-128-CBC + PKCS7 + Base64，对应 `api/cipher.py::AESCipher.encrypt`。
/// key 与 iv 都是 `CX_AES_KEY`（Python: self.key == self.iv == AESKey）。
pub fn aes_encrypt_cx(plaintext: &str) -> String {
    let enc = AesCbcEnc::new(CX_AES_KEY.into(), CX_AES_KEY.into());
    let ct = enc.encrypt_padded_vec_mut::<Pkcs7>(plaintext.as_bytes());
    B64.encode(ct)
}

/// AES-128-CBC 解密（自检用）。
pub fn aes_decrypt_cx(ciphertext_b64: &str) -> Result<String> {
    let ct = B64
        .decode(ciphertext_b64)
        .map_err(|e| CxError::msg(format!("Base64 解码失败: {e}")))?;
    let dec = AesCbcDec::new(CX_AES_KEY.into(), CX_AES_KEY.into());
    let pt = dec
        .decrypt_padded_vec_mut::<Pkcs7>(&ct)
        .map_err(|e| CxError::msg(format!("AES 解密失败: {e}")))?;
    String::from_utf8(pt).map_err(|e| CxError::msg(format!("UTF-8 解码失败: {e}")))
}

/// MD5 摘要（小写 hex）。
pub fn md5_hex(data: &str) -> String {
    let mut hasher = Md5::new();
    hasher.update(data.as_bytes());
    hex::encode(hasher.finalize())
}

/// 视频心跳 enc（对应 `api/base.py::get_enc`）。
/// 拼接顺序：clazzId、userid、jobid、objectId、playingTime*1000、盐、
/// duration*1000、"0_{duration}"（后三者 duration 用原始秒数）。
pub fn video_enc(
    clazz_id: &str,
    userid: &str,
    jobid: &str,
    object_id: &str,
    playing_time: i64,
    duration: i64,
) -> String {
    let raw = format!(
        "[{clazz_id}][{userid}][{jobid}][{object_id}][{}][{ENC_SALT}][{}][0_{duration}]",
        playing_time * 1000,
        duration * 1000,
    );
    md5_hex(&raw)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_aes_roundtrip() {
        let plain = r#"{"hello":"world","n":42}"#;
        let ct = aes_encrypt_cx(plain);
        assert_eq!(aes_decrypt_cx(&ct).unwrap(), plain);
    }

    /// 与 node crypto（与服务器行为一致的独立实现）交叉验证
    #[test]
    fn test_aes_cross_reference() {
        assert_eq!(aes_encrypt_cx("13800000000"), "ZBjZ8C7FsVyCJ12TKWWRSQ==");
    }

    #[test]
    fn test_video_enc_cross_reference() {
        // node: md5("[123][456][job-1][obj1][30000][d_yHJ!$pdA~5][100000][0_100]")
        assert_eq!(
            video_enc("123", "456", "job-1", "obj1", 30, 100),
            "70c69470ec24156c80992000dc915bf0"
        );
    }
}
