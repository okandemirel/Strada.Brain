//! The categories of a failure, and what to do about each.

use sb_contracts::learning::types::ErrorCategory as LearningErrorCategory;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ErrorCategory {
    MissingType,
    UndefinedSymbol,
    MissingMember,
    TypeMismatch,
    Syntax,
    MissingReference,
    Duplicate,
    Access,
    Override,
    NullSafety,
    BuildConfig,
    Dependency,
    TestFailure,
    Runtime,
    Unknown,
}

impl ErrorCategory {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::MissingType => "missing_type",
            Self::UndefinedSymbol => "undefined_symbol",
            Self::MissingMember => "missing_member",
            Self::TypeMismatch => "type_mismatch",
            Self::Syntax => "syntax",
            Self::MissingReference => "missing_reference",
            Self::Duplicate => "duplicate",
            Self::Access => "access",
            Self::Override => "override",
            Self::NullSafety => "null_safety",
            Self::BuildConfig => "build_config",
            Self::Dependency => "dependency",
            Self::TestFailure => "test_failure",
            Self::Runtime => "runtime",
            Self::Unknown => "unknown",
        }
    }

    pub(super) fn recovery(self) -> &'static str {
        match self {
            Self::MissingType => {
                "Add the correct 'using' directive or verify the type name. grep for the type in the project to find its namespace."
            }
            Self::UndefinedSymbol => {
                "Variable/method not in scope. Check for typos, missing declarations, or wrong scope."
            }
            Self::MissingMember => {
                "Type lacks this member. Read the type definition to find available members."
            }
            Self::TypeMismatch => {
                "Incompatible types. Check expected vs actual. May need a cast or conversion."
            }
            Self::Syntax => {
                "Fix syntax at the indicated position. Common: missing semicolons, braces, parentheses."
            }
            Self::MissingReference => "Add a project/package reference in .csproj.",
            Self::Duplicate => "Symbol already exists. Rename or remove the duplicate definition.",
            Self::Access => {
                "Member is inaccessible. Change access modifier or use correct access path."
            }
            Self::Override => {
                "Override signature must match base. Check return type, parameters, virtual/abstract."
            }
            Self::NullSafety => {
                "Nullable reference issue. Add null checks or use '!' / '?' operators."
            }
            Self::BuildConfig => {
                "MSBuild config issue. Check .csproj target framework and property groups."
            }
            Self::Dependency => "Package issue. Run 'dotnet restore' or check versions in .csproj.",
            Self::TestFailure => {
                "Assertion failed. Check expected vs actual values in the code under test."
            }
            Self::Runtime => "Runtime error. Check stack trace for root cause.",
            Self::Unknown => "Analyze the error message and fix the issue.",
        }
    }

    /// The learning category of a recovery category.
    pub(super) fn learning(self) -> LearningErrorCategory {
        match self {
            Self::MissingType
            | Self::UndefinedSymbol
            | Self::MissingMember
            | Self::TypeMismatch
            | Self::Duplicate
            | Self::Override
            | Self::NullSafety => LearningErrorCategory::Validation,
            Self::Syntax => LearningErrorCategory::Syntax,
            Self::MissingReference | Self::BuildConfig | Self::Dependency => {
                LearningErrorCategory::Resource
            }
            Self::Access => LearningErrorCategory::Permission,
            Self::TestFailure | Self::Runtime => LearningErrorCategory::Runtime,
            Self::Unknown => LearningErrorCategory::Unknown,
        }
    }
}

/// A C# or MSBuild code's category; by its prefix for a code the table does not hold.
pub(super) fn category_of(code: &str) -> ErrorCategory {
    use ErrorCategory as C;
    match code {
        "CS0246" | "CS0234" | "CS0400" | "CS1069" => C::MissingType,
        "CS0103" | "CS0118" | "CS0841" => C::UndefinedSymbol,
        "CS1061" | "CS0117" | "CS0176" | "CS1501" | "CS7036" => C::MissingMember,
        "CS0029" | "CS0266" | "CS1503" | "CS0030" | "CS0039" => C::TypeMismatch,
        "CS1002" | "CS1003" | "CS1513" | "CS1514" | "CS1519" | "CS1520" | "CS1525" | "CS1026"
        | "CS1022" => C::Syntax,
        "CS0012" | "CS0006" => C::MissingReference,
        "CS0101" | "CS0102" | "CS0111" | "CS0128" => C::Duplicate,
        "CS0122" | "CS0143" => C::Access,
        "CS0115" | "CS0506" | "CS0507" | "CS0534" | "CS0535" => C::Override,
        "CS8600" | "CS8601" | "CS8602" | "CS8603" | "CS8604" | "CS8618" | "CS8625" => C::NullSafety,
        _ if code.starts_with("CS") => C::Unknown,
        _ if code.starts_with("MSB") => C::BuildConfig,
        _ if code.starts_with("NU") => C::Dependency,
        _ => C::Unknown,
    }
}
