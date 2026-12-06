//! The port for running an external program, and the value objects that describe the run.

use std::fmt;
use std::future::Future;
use std::path::PathBuf;

use crate::source::Reason;

/// The executable to run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Program(String);

impl Program {
    /// The executable named `name`, looked up in the `PATH` unless it is a path.
    #[must_use]
    pub fn new<Name: Into<String>>(name: Name) -> Self {
        Self(name.into())
    }

    /// The name or path of the executable.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// One command-line argument.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Argument(String);

impl Argument {
    /// The argument `text`.
    #[must_use]
    pub fn new<Text: Into<String>>(text: Text) -> Self {
        Self(text.into())
    }

    /// The argument as text.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// The command-line arguments, in order.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Arguments(Vec<Argument>);

impl Arguments {
    /// The arguments in order.
    #[must_use]
    pub fn as_slice(&self) -> &[Argument] {
        &self.0
    }

    fn push(&mut self, argument: Argument) {
        self.0.push(argument);
    }
}

/// The name of an environment variable.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VariableName(String);

impl VariableName {
    /// The variable named `name`.
    #[must_use]
    pub fn new<Name: Into<String>>(name: Name) -> Self {
        Self(name.into())
    }

    /// The name as text.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// The value of an environment variable; it can be a secret, so it never prints.
#[derive(Clone, PartialEq, Eq)]
pub struct VariableValue(String);

impl VariableValue {
    /// The value `text`.
    #[must_use]
    pub fn new<Text: Into<String>>(text: Text) -> Self {
        Self(text.into())
    }

    /// The value as text.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for VariableValue {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("VariableValue(<redacted>)")
    }
}

/// A variable set for the child.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Variable {
    name: VariableName,
    value: VariableValue,
}

impl Variable {
    /// The variable `name` set to `value`.
    #[must_use]
    pub const fn new(name: VariableName, value: VariableValue) -> Self {
        Self { name, value }
    }

    /// The name of the variable.
    #[must_use]
    pub const fn name(&self) -> &VariableName {
        &self.name
    }

    /// The value of the variable.
    #[must_use]
    pub const fn value(&self) -> &VariableValue {
        &self.value
    }
}

/// The variables set for the child.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Variables(Vec<Variable>);

impl Variables {
    /// The variables in the order they were set; a later one wins.
    #[must_use]
    pub fn as_slice(&self) -> &[Variable] {
        &self.0
    }

    fn push(&mut self, variable: Variable) {
        self.0.push(variable);
    }
}

/// The names of the variables the child may inherit.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct VariableNames(Vec<VariableName>);

impl VariableNames {
    /// The names in order.
    #[must_use]
    pub fn as_slice(&self) -> &[VariableName] {
        &self.0
    }
}

impl FromIterator<VariableName> for VariableNames {
    fn from_iter<Names: IntoIterator<Item = VariableName>>(names: Names) -> Self {
        Self(names.into_iter().collect())
    }
}

/// Which of the parent's environment the child sees.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Inheritance {
    /// All of it.
    Everything,
    /// Only the variables with these names, when the parent has them set.
    Only(VariableNames),
}

/// The directory the child starts in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Directory(PathBuf);

impl Directory {
    /// The directory at `path`.
    #[must_use]
    pub fn new<Path: Into<PathBuf>>(path: Path) -> Self {
        Self(path.into())
    }

    /// The path of the directory.
    #[must_use]
    pub fn as_path(&self) -> &std::path::Path {
        &self.0
    }
}

/// What the child runs in: the environment it sees and where it starts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Surroundings {
    inheritance: Inheritance,
    variables: Variables,
    directory: Option<Directory>,
}

impl Surroundings {
    /// The child sees all of the parent's environment.
    #[must_use]
    pub fn everything() -> Self {
        Self::with(Inheritance::Everything)
    }

    /// The child sees only the parent's variables called `names`.
    #[must_use]
    pub fn only(names: &[&str]) -> Self {
        let names = names.iter().map(|name| VariableName::new(*name)).collect();
        Self::with(Inheritance::Only(names))
    }

    fn with(inheritance: Inheritance) -> Self {
        Self {
            inheritance,
            variables: Variables::default(),
            directory: None,
        }
    }

    /// Which of the parent's variables the child sees.
    #[must_use]
    pub const fn inheritance(&self) -> &Inheritance {
        &self.inheritance
    }

    /// The variables set on top of the inherited ones.
    #[must_use]
    pub const fn variables(&self) -> &Variables {
        &self.variables
    }

    /// The directory the child starts in, when it is not the parent's.
    #[must_use]
    pub const fn directory(&self) -> Option<&Directory> {
        self.directory.as_ref()
    }
}

/// What the child reads on its standard input; it can be a secret, so it never prints.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct Input(String);

impl Input {
    /// The input `text`.
    #[must_use]
    pub fn new<Text: Into<String>>(text: Text) -> Self {
        Self(text.into())
    }

    /// Whether there is nothing to feed.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// The input as bytes.
    #[must_use]
    pub const fn as_bytes(&self) -> &[u8] {
        self.0.as_bytes()
    }
}

impl fmt::Debug for Input {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("Input(<redacted>)")
    }
}

/// One run of an external program.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProcessRequest {
    program: Program,
    arguments: Arguments,
    surroundings: Surroundings,
    input: Input,
}

impl ProcessRequest {
    /// A run of `program` with no arguments, no input and `surroundings`.
    #[must_use]
    pub fn new(program: Program, surroundings: Surroundings) -> Self {
        Self {
            program,
            arguments: Arguments::default(),
            surroundings,
            input: Input::default(),
        }
    }

    /// Add one argument.
    #[must_use]
    pub fn argument<Text: Into<String>>(mut self, text: Text) -> Self {
        self.arguments.push(Argument::new(text));
        self
    }

    /// Add several arguments, in order.
    #[must_use]
    pub fn arguments<Texts>(self, texts: Texts) -> Self
    where
        Texts: IntoIterator,
        Texts::Item: Into<String>,
    {
        texts.into_iter().fold(self, Self::argument)
    }

    /// Set the variable `name` for the child.
    #[must_use]
    pub fn variable<Name: Into<String>, Text: Into<String>>(
        mut self,
        name: Name,
        text: Text,
    ) -> Self {
        let variable = Variable::new(VariableName::new(name), VariableValue::new(text));
        self.surroundings.variables.push(variable);
        self
    }

    /// Start the child in `path`.
    #[must_use]
    pub fn in_directory<Path: Into<PathBuf>>(mut self, path: Path) -> Self {
        self.surroundings.directory = Some(Directory::new(path));
        self
    }

    /// Feed `text` to the child's standard input.
    #[must_use]
    pub fn input<Text: Into<String>>(mut self, text: Text) -> Self {
        self.input = Input::new(text);
        self
    }

    /// The program to run.
    #[must_use]
    pub const fn program(&self) -> &Program {
        &self.program
    }

    /// The arguments, in order.
    #[must_use]
    pub const fn argument_list(&self) -> &Arguments {
        &self.arguments
    }

    /// The environment and directory of the run.
    #[must_use]
    pub const fn surroundings(&self) -> &Surroundings {
        &self.surroundings
    }

    /// What the child reads on its standard input.
    #[must_use]
    pub const fn stdin(&self) -> &Input {
        &self.input
    }
}

/// How a program ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Exit(Option<i32>);

impl Exit {
    /// The program exited with `code`.
    #[must_use]
    pub const fn code(code: i32) -> Self {
        Self(Some(code))
    }

    /// The program was ended by a signal, so it has no exit code.
    #[must_use]
    pub const fn signalled() -> Self {
        Self(None)
    }

    /// The exit code, when the program exited by itself.
    #[must_use]
    pub const fn exit_code(self) -> Option<i32> {
        self.0
    }

    /// Whether the program exited with code 0.
    #[must_use]
    pub fn succeeded(self) -> bool {
        self.0 == Some(0)
    }
}

impl fmt::Display for Exit {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.0 {
            Some(code) => write!(formatter, "exit status: {code}"),
            None => formatter.write_str("terminated by a signal"),
        }
    }
}

/// What a program printed.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Printed(Vec<u8>);

impl Printed {
    /// The printed `bytes`.
    #[must_use]
    pub const fn new(bytes: Vec<u8>) -> Self {
        Self(bytes)
    }

    /// The printed bytes.
    #[must_use]
    pub fn as_bytes(&self) -> &[u8] {
        &self.0
    }
}

/// What a finished program left behind.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProcessOutput {
    exit: Exit,
    stdout: Printed,
    stderr: Printed,
}

impl ProcessOutput {
    /// A program that ended as `exit` and printed `stdout` and `stderr`.
    #[must_use]
    pub const fn new(exit: Exit, stdout: Printed, stderr: Printed) -> Self {
        Self {
            exit,
            stdout,
            stderr,
        }
    }

    /// How the program ended.
    #[must_use]
    pub const fn exit(&self) -> Exit {
        self.exit
    }

    /// What the program printed on its standard output.
    #[must_use]
    pub fn stdout(&self) -> &[u8] {
        self.stdout.as_bytes()
    }

    /// What the program printed on its standard error.
    #[must_use]
    pub fn stderr(&self) -> &[u8] {
        self.stderr.as_bytes()
    }
}

/// Runs external programs.
pub trait Process {
    /// Run `request` to completion. Dropping the returned future ends the child.
    ///
    /// # Errors
    ///
    /// Returns a [`Reason`] that names only the failure kind, never the command line, the
    /// environment or the output.
    fn run(
        &self,
        request: &ProcessRequest,
    ) -> impl Future<Output = Result<ProcessOutput, Reason>> + Send;
}
