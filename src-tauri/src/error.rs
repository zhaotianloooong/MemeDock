use serde::ser::{Serialize, SerializeStruct, Serializer};

/// 统一错误类型；IPC 序列化为 `{ code, message }`，与前端 `AppError` 对应。
#[derive(Debug, thiserror::Error)]
pub enum AppError {
    #[error("数据库错误：{0}")]
    Database(#[from] rusqlite::Error),
    #[error("文件读写失败：{0}")]
    Io(#[from] std::io::Error),
    #[error("图像处理失败：{0}")]
    Image(#[from] image::ImageError),
    #[error("{message}")]
    Coded {
        code: &'static str,
        message: String,
    },
    #[error("内部错误：{0}")]
    Internal(String),
}

impl AppError {
    pub fn code(&self) -> &'static str {
        match self {
            Self::Database(_) => "db_error",
            Self::Io(_) => "io_error",
            Self::Image(_) => "image_error",
            Self::Coded { code, .. } => code,
            Self::Internal(_) => "internal_error",
        }
    }

    pub fn coded(code: &'static str, message: impl Into<String>) -> Self {
        Self::Coded {
            code,
            message: message.into(),
        }
    }

    pub fn internal(message: impl Into<String>) -> Self {
        Self::Internal(message.into())
    }
}

impl Serialize for AppError {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut state = serializer.serialize_struct("AppError", 2)?;
        state.serialize_field("code", self.code())?;
        state.serialize_field("message", &self.to_string())?;
        state.end()
    }
}
