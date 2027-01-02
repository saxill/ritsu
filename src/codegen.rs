//! Turns the typed program into machine code, using Cranelift.

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};

use cranelift_codegen::inline::{Inline, InlineCommand};
use cranelift_codegen::ir::condcodes::{FloatCC, IntCC};
use cranelift_codegen::ir::{
    AbiParam, AliasRegionData, Block, ExternalName, Function, Inst, MemFlagsData, Opcode, FuncRef, InstBuilder, Signature, StackSlotData, StackSlotKind, TrapCode, Value, types};
use cranelift_codegen::Context;
use cranelift_codegen::settings::{self, Configurable};
use cranelift_frontend::{FunctionBuilder, FunctionBuilderContext, Variable};
use cranelift_module::{DataDescription, DataId, FuncId, Linkage, Module, default_libcall_names};
use cranelift_object::{ObjectBuilder, ObjectModule};

use crate::cache::{self, Cache};
use crate::typed::{Best, BinOp, Expr, ExprKind, Func, Look, Over, Parallel, Part, Program, Stmt, StmtKind, Try, Type, each_stmt};

type Failure = String;

fn machine_type(ty: &Type) -> types::Type {
    match ty {
        Type::Int => types::I64,
        Type::Float => types::F64,
        Type::Bool => types::I8,
        // An address.
        Type::Str | Type::List(_) | Type::Dict(..) | Type::Record(_) | Type::Group(_) => types::I64,
        Type::Unknown(_) | Type::Nothing => unreachable!("the checker leaves no such values"),
    }
}

/// A whole number or an address, a float, and a bool.
const I: types::Type = types::I64;
const F: types::Type = types::F64;
const B: types::Type = types::I8;

/// The functions in the runtime library: name, inputs, output.
const RUNTIME: &[(&str, &[types::Type], Option<types::Type>)] = &[
    ("rt_start", &[I, I], None),
    ("rt_print_int", &[I], None),
    ("rt_print_float", &[F], None),
    ("rt_print_bool", &[B], None),
    ("rt_print_space", &[], None),
    ("rt_print_str", &[I], None),
    ("rt_str_eq", &[I, I], Some(B)),
    ("rt_print_line", &[], None),
    ("rt_fail_divide", &[I], None),
    ("rt_fail_overflow", &[I], None),
    ("rt_fail_shift", &[I], None),
    ("rt_range_len", &[I, I, I, I], Some(I)),
    ("rt_unpack", &[I, I, I], Some(I)),
    ("rt_ord", &[I, I], Some(I)),
    ("rt_chr", &[I, I], Some(I)),
    ("rt_str_reverse", &[I], Some(I)),
    ("rt_str_words", &[I], Some(I)),
    ("rt_str_lines", &[I], Some(I)),
    ("rt_str_is_digit", &[I], Some(B)),
    ("rt_str_is_letter", &[I], Some(B)),
    ("rt_str_is_space", &[I], Some(B)),
    ("rt_float_to_int", &[F, I], Some(I)),
    ("rt_float_mod", &[F, F], Some(F)),
    ("rt_float_floor_div", &[F, F], Some(F)),
    ("rt_finish", &[], None),
    ("rt_str_join", &[I, I, B], Some(I)),
    ("rt_str_cmp", &[I, I], Some(I)),
    ("rt_str_len", &[I], Some(I)),
    ("rt_str_at", &[I, I, I], Some(I)),
    ("rt_str_chars", &[I], Some(I)),
    ("rt_str_upper", &[I], Some(I)),
    ("rt_str_lower", &[I], Some(I)),
    ("rt_str_trim", &[I], Some(I)),
    ("rt_str_visible", &[I], Some(I)),
    ("rt_str_split", &[I, I, I], Some(I)),
    ("rt_str_replace", &[I, I, I], Some(I)),
    ("rt_str_starts_with", &[I, I], Some(B)),
    ("rt_str_ends_with", &[I, I], Some(B)),
    ("rt_str_find", &[I, I], Some(I)),
    ("rt_str_count", &[I, I], Some(I)),
    ("rt_str_part", &[I, I, I], Some(I)),
    ("rt_str_repeat", &[I, I, I], Some(I)),
    ("rt_mix_new", &[I], Some(I)),
    ("rt_mix_int", &[I, I, I], Some(I)),
    ("rt_mix_float", &[I, F, I], Some(I)),
    ("rt_mix_bool", &[I, B, I], Some(I)),
    ("rt_mix_str", &[I, I, I], Some(I)),
    ("rt_mix_value", &[I, I, I, I], Some(I)),
    ("rt_str_contains", &[I, I], Some(B)),
    ("rt_int_to_str", &[I], Some(I)),
    ("rt_float_to_str", &[F], Some(I)),
    ("rt_bool_to_str", &[B], Some(I)),
    ("rt_str_to_int", &[I, I], Some(I)),
    ("rt_str_to_float", &[I, I], Some(F)),
    ("rt_list_new", &[I], Some(I)),
    ("rt_list_add", &[I, I], None),
    ("rt_list_pop", &[I, I], Some(I)),
    ("rt_list_join", &[I, I], Some(I)),
    ("rt_list_best", &[I, I, I, I, I], Some(I)),
    ("rt_list_sort", &[I, I, I], None),
    ("rt_list_reverse", &[I], None),
    ("rt_list_shuffle", &[I], None),
    ("rt_list_pick", &[I, I], Some(I)),
    ("rt_list_find", &[I, I, I], Some(I)),
    ("rt_list_count", &[I, I, I], Some(I)),
    ("rt_list_part", &[I, I, I, I], Some(I)),
    ("rt_list_repeat", &[I, I, I, I], Some(I)),
    ("rt_list_extend", &[I, I, I, B], None),
    ("rt_list_insert", &[I, I, I], None),
    ("rt_list_take", &[I, I, I], Some(I)),
    ("rt_dict_new", &[I], Some(I)),
    ("rt_dict_at", &[I, I, I, I], Some(I)),
    ("rt_dict_place", &[I, I, I, B], Some(I)),
    ("rt_dict_get", &[I, I, I, I], Some(I)),
    ("rt_dict_has", &[I, I, I], Some(B)),
    ("rt_dict_pop", &[I, I, I, I], Some(I)),
    ("rt_dict_keys", &[I, I], Some(I)),
    ("rt_dict_values", &[I, I], Some(I)),
    ("rt_list_contains", &[I, I, I], Some(B)),
    ("rt_fail_position", &[I, I, I], None),
    ("rt_record_new", &[I], Some(I)),
    ("rt_copy", &[I, I], Some(I)),
    ("rt_free", &[I, I], None),
    ("rt_same", &[I, I, I], Some(B)),
    ("rt_json_write", &[I, I, I], Some(I)),
    ("rt_json_read", &[I, I, I], Some(I)),
    ("rt_env", &[I], Some(I)),
    ("rt_http_get", &[I, I, I], Some(I)),
    ("rt_http_once", &[I, I, I, I], Some(I)),
    ("rt_http_post", &[I, I, I, B, I], Some(I)),
    ("rt_http_request", &[I, I, I, I, B, I], Some(I)),
    ("rt_print_value", &[I, I], None),
    ("rt_agent_ask", &[I, I, I], Some(I)),
    ("rt_agent_go_on", &[I, I, I, I, I, I], Some(I)),
    ("rt_int_power", &[I, I, I], Some(I)),
    ("rt_float_power", &[F, F, I], Some(F)),
    ("rt_int_abs", &[I, I], Some(I)),
    ("rt_float_abs", &[F, I], Some(F)),
    ("rt_round", &[F, I], Some(I)),
    ("rt_round_to", &[F, I, I], Some(F)),
    ("rt_sum_int", &[I, I], Some(I)),
    ("rt_sum_float", &[I, I], Some(F)),
    ("rt_any", &[I, I], Some(B)),
    ("rt_all", &[I, I], Some(B)),
    ("rt_math_floor", &[F, I], Some(I)),
    ("rt_math_ceil", &[F, I], Some(I)),
    ("rt_math_sqrt", &[F, I], Some(F)),
    ("rt_math_sin", &[F], Some(F)),
    ("rt_math_cos", &[F], Some(F)),
    ("rt_math_tan", &[F], Some(F)),
    ("rt_math_asin", &[F, I], Some(F)),
    ("rt_math_acos", &[F, I], Some(F)),
    ("rt_math_atan", &[F], Some(F)),
    ("rt_math_atan2", &[F, F], Some(F)),
    ("rt_math_log", &[F, I], Some(F)),
    ("rt_math_log2", &[F, I], Some(F)),
    ("rt_math_log10", &[F, I], Some(F)),
    ("rt_math_exp", &[F], Some(F)),
    ("rt_random_int", &[I, I, I], Some(I)),
    ("rt_random_float", &[], Some(F)),
    ("rt_random_seed", &[I], None),
    ("rt_time_now", &[], Some(F)),
    ("rt_time_sleep", &[F, I], None),
    ("rt_time_text", &[F, I], Some(I)),
    ("rt_sqlite_query", &[I, I, I, I], Some(I)),
    ("rt_sqlite_run", &[I, I, I, I], Some(I)),
    ("rt_sqlite_together", &[I, I, I, I], Some(I)),
    ("rt_input", &[I, I], Some(I)),
    ("rt_args", &[], Some(I)),
    ("rt_run", &[I, I, F, I, I], Some(I)),
    ("rt_exit", &[I, I], None),
    ("rt_fail_with", &[I, I], None),
    ("rt_show", &[I, I], Some(I)),
    ("rt_try", &[I, I, I], Some(I)),
    ("rt_keep", &[I, I, I], None),
    ("rt_adopt", &[I, I], Some(I)),
    ("rt_parallel", &[I, I], None),
    ("rt_parallel_for", &[I, I], None),
    ("rt_test", &[I, I], None),
    ("rt_tests_done", &[], Some(I)),
    ("rt_files", &[I], None),
    ("rt_file_read", &[I, I], Some(I)),
    ("rt_file_write", &[I, I, I], None),
    ("rt_file_replace", &[I, I, I], None),
    ("rt_file_append", &[I, I, I], None),
    ("rt_file_exists", &[I], Some(B)),
    ("rt_file_list", &[I, I], Some(I)),
    ("rt_file_real", &[I, I], Some(I)),
    ("rt_file_size", &[I, I], Some(I)),
    ("rt_file_delete", &[I, I], None),
    ("rt_file_make_folder", &[I, I], None),
    ("rt_serving", &[], None),
    ("rt_serve", &[I], Some(I)),
    ("rt_web_port", &[I, I, I], None),
    ("rt_web_at", &[I, I, I], None),
    ("rt_web_stop", &[I, I, I, I], None),
    ("rt_web_redirect", &[I, I], None),
    ("rt_web_file", &[I, I, I], None),
    ("rt_web_header", &[I, I], Some(I)),
    ("rt_web_cookie", &[I, I], Some(I)),
    ("rt_web_body", &[I], Some(I)),
    ("rt_web_set_header", &[I, I, I], None),
    ("rt_web_set_cookie", &[I, I, F, I], None),
    ("rt_web_set_status", &[I, I], None),
    ("rt_html_safe", &[I], Some(I)),
    ("rt_html_link", &[I], Some(I)),
    ("rt_html_join", &[I], Some(I)),
];

/// The offsets of a list's parts. Must match `List` in runtime/values.rs.
const LIST_LEN: i32 = 0;
const LIST_DATA: i32 = 8;
const LIST_ROOM: i32 = 16;

/// The same for `Dict` in runtime/dict.rs, whose length comes first too.
const DICT_ENTRIES: i32 = 8;
const DICT_USED: i32 = 16;
/// The parts of each entry. The first one is 0 if it was taken out.
const ENTRY_SIZE: i64 = 24;
const ENTRY_KEY: i32 = 8;
const ENTRY_VALUE: i32 = 16;

/// A copy the compiler had to make: its line and what is copied.
pub type Copied = (usize, String);

/// What every function being made needs to know about the whole program.
struct Shared<'a> {
    module: ObjectModule,
    runtime: Vec<(&'static str, FuncId)>,
    funcs: Vec<FuncId>,
    program: &'a Program,
    /// The runtime's description of each type, made when first needed.
    kinds: HashMap<Type, DataId>,
    copies: Vec<Copied>,
    /// The lines of each "try", which are functions of their own.
    tries: Vec<(FuncId, Context)>,
    /// Where each value is that every function can read.
    constants: Vec<DataId>,
    /// Where the line numbers of the function being made go, and those so far.
    lines: Option<(DataId, Vec<u64>)>,
}

/// Produce the bytes of an object file for one kind of computer, and the copies it makes.
pub struct Object {
    pub bytes: Vec<u8>,
    pub copies: Vec<Copied>,
    /// How many functions had their machine code made now, and how many had it kept.
    pub made: usize,
    pub reused: usize,
}

pub fn object_file(program: &Program, triple: &str, cache: &Cache) -> Result<Object, Failure> {
    let mut flags = settings::builder();
    flags.set("opt_level", "speed").map_err(|e| e.to_string())?;
    // Windows moves programs in memory in its own way.
    let is_pic = if triple.contains("windows") { "false" } else { "true" };
    flags.set("is_pic", is_pic).map_err(|e| e.to_string())?;
    // Only instructions that every such computer has, not just this one.
    let isa = cranelift_codegen::isa::lookup_by_name(triple).map_err(|e| e.to_string())?;
    let isa = isa.finish(settings::Flags::new(flags)).map_err(|e| e.to_string())?;
    let builder = ObjectBuilder::new(isa, "ritsu", default_libcall_names()).map_err(|e| e.to_string())?;
    let mut module = ObjectModule::new(builder);

    let mut runtime = Vec::new();
    for (name, inputs, output) in RUNTIME {
        let sig = signature(&module, inputs, *output);
        let id = module.declare_function(name, Linkage::Import, &sig).map_err(|e| e.to_string())?;
        runtime.push((*name, id));
    }

    let mut funcs = Vec::new();
    for (i, f) in program.funcs.iter().enumerate() {
        let inputs: Vec<_> = f.locals[..f.params].iter().map(machine_type).collect();
        let sig = signature(&module, &inputs, f.returns.as_ref().map(machine_type));
        // Numbered, because a test may be called what a function is called.
        let symbol = format!("rit_{i}_{}", f.name);
        let id = module.declare_function(&symbol, Linkage::Local, &sig).map_err(|e| e.to_string())?;
        funcs.push((id, sig));
    }
    let main_sig = signature(&module, &[types::I32, I], Some(types::I32));
    let main_id = module.declare_function("main", Linkage::Export, &main_sig).map_err(|e| e.to_string())?;

    let mut constants = Vec::new();
    for _ in &program.constants {
        let id = module.declare_anonymous_data(true, false).map_err(|e| e.to_string())?;
        let mut data = DataDescription::new();
        data.define_zeroinit(8);
        data.set_align(8);
        module.define_data(id, &data).map_err(|e| e.to_string())?;
        constants.push(id);
    }

    let ids = funcs.iter().map(|(id, _)| *id).collect();
    let mut shared = Shared { module, runtime, funcs: ids, program, kinds: HashMap::new(), copies: Vec::new(), tries: Vec::new(), constants, lines: None };
    let mut made: Vec<(&Func, FuncId, Context)> = Vec::new();
    for (f, (id, sig)) in program.funcs.iter().zip(funcs) {
        let context = define(&mut shared, f, sig, false);
        shared.keep_lines();
        made.push((f, id, context));
        made.extend(shared.tries.drain(..).map(|(id, context)| (f, id, context)));
    }
    let context = define(&mut shared, &program.main, main_sig, true);
    shared.keep_lines();
    made.push((&program.main, main_id, context));
    made.extend(shared.tries.drain(..).map(|(id, context)| (&program.main, id, context)));

    let mut small = Small(HashMap::new());
    let own: HashSet<FuncId> = made.iter().map(|(_, id, _)| *id).collect();
    for (_, id, context) in &made {
        if is_worth_pasting(&context.func, &own) {
            small.0.insert(*id, context.func.clone());
        }
    }
    // Pasting is quick, and comes first, so that what is looked up in the cache
    // includes what was pasted: a change to a small function reaches its callers.
    for (f, _, context) in &mut made {
        context.inline(&mut small).map_err(|e| format!("{}: {e}", f.name))?;
    }
    let contexts = made.iter_mut().map(|(_, _, context)| context).collect();
    let compiled = cache::compile_all(shared.module.isa(), cache, contexts);
    // Put in the file in the order of the program, whichever thread finished first.
    let mut kept = Vec::with_capacity(made.len());
    for ((f, id, context), one) in made.iter().zip(compiled) {
        let failed = |e: String| format!("{}: {e}", f.name);
        let one = one.map_err(failed)?;
        let relocs = one.code.relocs(&context.func, *id);
        let defined = shared.module.define_function_bytes(*id, one.code.alignment, &one.code.bytes, &relocs);
        defined.map_err(|e| failed(format!("{e:?}")))?;
        kept.push(one);
    }
    cache.save(&kept);
    let reused = kept.iter().filter(|one| one.reused).count();

    let mut copies = shared.copies;
    copies.sort();
    let bytes = shared.module.finish().emit().map_err(|e| e.to_string())?;
    Ok(Object { bytes, copies, made: kept.len() - reused, reused })
}

impl Shared<'_> {
    /// Write out the line numbers the function just made mentions.
    fn keep_lines(&mut self) {
        let Some((id, lines)) = self.lines.take() else { return };
        let mut data = DataDescription::new();
        data.define(lines.iter().flat_map(|line| line.to_le_bytes()).collect());
        data.set_align(8);
        self.module.define_data(id, &data).expect("new data");
    }

    /// Put a text in the program's own data: its length, 0 for "never free
    /// this", and its bytes. Must match `Str` in runtime/values.rs.
    fn text(&mut self, text: &str) -> DataId {
        let mut bytes = (text.len() as u64).to_le_bytes().to_vec();
        bytes.extend_from_slice(&0u64.to_le_bytes());
        bytes.extend_from_slice(text.as_bytes());
        let mut data = DataDescription::new();
        data.define(bytes.into_boxed_slice());
        self.data(&mut data)
    }

    fn data(&mut self, data: &mut DataDescription) -> DataId {
        let id = self.module.declare_anonymous_data(false, false).expect("a new data name");
        data.set_align(8);
        self.module.define_data(id, data).expect("new data");
        id
    }

    /// Describe a type to the runtime. Must match `Kind` in runtime/values.rs.
    fn kind(&mut self, ty: &Type) -> DataId {
        if let Some(id) = self.kinds.get(ty) {
            return *id;
        }
        // Known before it is filled in, because a type can hold a list of itself.
        let id = self.module.declare_anonymous_data(false, false).expect("a new data name");
        self.kinds.insert(ty.clone(), id);
        let defaults = if let Type::Record(name) = ty { &self.program.defaults[name][..] } else { &[] };
        self.define_kind(id, ty, defaults);
        id
    }

    /// `defaults` says, as JSON, what fields are if they are left out.
    fn define_kind(&mut self, id: DataId, ty: &Type, defaults: &[Option<String>]) {
        let program = self.program;
        let (tag, fields) = match ty {
            Type::Int => (0u64, &[][..]),
            Type::Float => (1, &[][..]),
            Type::Bool => (2, &[][..]),
            Type::Str => (3, &[][..]),
            Type::List(_) => (4, &[][..]),
            Type::Record(name) => (5, program.records[name].as_slice()),
            Type::Group(fields) => (5, fields.as_slice()),
            Type::Dict(..) => (6, &[][..]),
            Type::Unknown(_) | Type::Nothing => unreachable!("the checker leaves no such values"),
        };
        let mut count = fields.len() as u64;
        let mut addresses = Vec::new();
        match ty {
            Type::List(of) => addresses.push((8, self.kind(of))),
            Type::Dict(key, value) => {
                addresses.push((8, self.kind(value)));
                count = if **key == Type::Str { 3 } else { 0 };
            }
            // Without the file it is from.
            Type::Record(name) => addresses.push((8, self.text(name.rsplit('.').next().unwrap_or(name)))),
            // Without a name it is shown as just the brackets.
            Type::Group(_) => addresses.push((8, self.text(""))),
            _ => {}
        }
        for (i, (name, ty)) in fields.iter().enumerate() {
            addresses.push((24 + 24 * i, self.text(name)));
            addresses.push((32 + 24 * i, self.kind(ty)));
            if let Some(Some(default)) = defaults.get(i) {
                addresses.push((40 + 24 * i, self.text(default)));
            }
        }
        let mut bytes = vec![0u8; 24 + 24 * fields.len()];
        bytes[..8].copy_from_slice(&tag.to_le_bytes());
        bytes[16..24].copy_from_slice(&count.to_le_bytes());
        let mut data = DataDescription::new();
        data.define(bytes.into_boxed_slice());
        data.set_align(8);
        for (at, target) in addresses {
            let target = self.module.declare_data_in_data(target, &mut data);
            data.write_data_addr(at as u32, target, 0);
        }
        self.module.define_data(id, &data).expect("new data");
    }
}

impl Shared<'_> {
    /// Describe an agent to the runtime. Must match `Agent` in runtime/tools.rs.
    fn agent(&mut self, index: usize, answer: Option<&Type>) -> DataId {
        let program = self.program;
        let agent = &program.agents[index];
        let mut addresses = vec![(0, self.text(&agent.name)), (8, self.text(&agent.about)), (16, self.text(&agent.model))];
        if let Some(ty) = answer {
            addresses.push((24, self.kind(ty)));
        }
        let mut data = DataDescription::new();
        let mut bytes = vec![0u8; 56 + 32 * agent.tools.len()];
        bytes[32..40].copy_from_slice(&(agent.tools.len() as u64).to_le_bytes());
        bytes[40..48].copy_from_slice(&(agent.rounds as u64).to_le_bytes());
        bytes[48..56].copy_from_slice(&(agent.tokens as u64).to_le_bytes());
        data.define(bytes.into_boxed_slice());
        for (i, tool) in agent.tools.iter().enumerate() {
            let (tool, at) = (&program.tools[*tool], 56 + 32 * i);
            addresses.push((at, self.text(&tool.name)));
            addresses.push((at + 8, self.text(&tool.about)));
            let input = self.module.declare_anonymous_data(false, false).expect("a new data name");
            self.define_kind(input, &tool.input, &tool.defaults);
            addresses.push((at + 16, input));
            let run = self.module.declare_func_in_data(self.funcs[tool.run], &mut data);
            data.write_function_addr(at as u32 + 24, run);
        }
        for (at, target) in addresses {
            let target = self.module.declare_data_in_data(target, &mut data);
            data.write_data_addr(at as u32, target, 0);
        }
        self.data(&mut data)
    }
}

fn signature(module: &ObjectModule, inputs: &[types::Type], output: Option<types::Type>) -> Signature {
    let mut sig = module.make_signature();
    // The runtime expects a bool to fill its register; Cranelift leaves the
    // rest of the register as it was unless told otherwise.
    sig.params.extend(inputs.iter().map(|t| if *t == types::I8 { AbiParam::new(*t).uext() } else { AbiParam::new(*t) }));
    sig.returns.extend(output.map(AbiParam::new));
    sig
}

/// Functions small enough to be put where they are called, instead of being called.
struct Small(HashMap<FuncId, Function>);

/// Which of the program's functions a call goes to.
fn called(caller: &Function, func: FuncRef) -> Option<FuncId> {
    let ExternalName::User(name) = caller.dfg.ext_funcs[func].name else { return None };
    let name = &caller.params.user_named_funcs()[name];
    // 0 is where cranelift-module keeps functions; 1 is data.
    (name.namespace == 0).then(|| FuncId::from_u32(name.index))
}

impl Inline for Small {
    fn inline(&mut self, caller: &Function, _: Inst, _: Opcode, callee: FuncRef, _: &[Value]) -> InlineCommand<'_> {
        // A function that has become very big gains nothing from growing more.
        let found = called(caller, callee).filter(|_| caller.dfg.num_insts() < 20_000).and_then(|id| self.0.get(&id));
        match found {
            Some(func) => InlineCommand::Inline { callee: Cow::Borrowed(func), visit_callee: false },
            None => InlineCommand::KeepCall,
        }
    }
}

/// Small, and calling none of the program's own functions, so also not itself.
fn is_worth_pasting(func: &Function, own: &HashSet<FuncId>) -> bool {
    let calls_own = func.dfg.ext_funcs.keys().any(|f| called(func, f).is_some_and(|id| own.contains(&id)));
    !calls_own && func.dfg.num_insts() <= 80
}

fn define(shared: &mut Shared, f: &Func, sig: Signature, is_main: bool) -> Context {
    let mut context = shared.module.make_context();
    context.func.signature = sig;
    let mut reused = FunctionBuilderContext::new();
    let (mut body, given) = Body::start(shared, &mut context, &mut reused, f, vec![0]);
    body.is_main = is_main;
    if is_main {
        let count = body.builder.ins().sextend(I, given[0]);
        body.call_runtime("rt_start", &[count, given[1]]);
        if body.shared.program.serves && body.shared.program.tests.is_none() {
            body.call_runtime("rt_serving", &[]);
        }
    } else {
        for (slot, input) in given.iter().enumerate() {
            body.put(slot, *input);
        }
    }
    if is_main && body.shared.program.files.len() > 1 {
        let files = body.shared.program.files.join("\n");
        let files = body.shared.text(&files);
        let files = body.data(files);
        body.call_runtime("rt_files", &[files]);
    }
    if is_main && body.shared.program.tests.is_some() {
        body.block(&f.body);
        let status = body.call_runtime("rt_tests_done", &[]).unwrap();
        let status = body.builder.ins().ireduce(types::I32, status);
        body.builder.ins().return_(&[status]);
    } else if !body.block(&f.body) {
        if is_main || f.returns.is_none() {
            body.leave(None);
        } else {
            // The checker has proved this point is never reached.
            body.builder.ins().trap(TrapCode::user(1).unwrap());
        }
    }
    body.finish();
    context
}

/// Whether a condition is small and only looks at numbers, so that it is worth
/// making its code twice.
fn is_simple(cond: &Expr) -> bool {
    let (mut parts, mut simple) = (0, true);
    cond.visit(&mut |e| {
        parts += 1;
        simple &= match &e.kind {
            ExprKind::Int(_) | ExprKind::Float(_) | ExprKind::Bool(_) | ExprKind::Local { .. } => true,
            ExprKind::Neg(_) | ExprKind::Not(_) | ExprKind::Pick { .. } | ExprKind::Len(_) => true,
            ExprKind::And(..) | ExprKind::Or(..) | ExprKind::Field(..) => true,
            ExprKind::Binary(_, a, _) => !a.ty.on_heap(),
            ExprKind::Index(list, _) => matches!(list.ty, Type::List(_)),
            _ => false,
        };
    });
    simple && parts <= 24
}

/// Whether a loop's body is so small that going round is a large part of the
/// work. Such a body is put in the program several times.
fn is_small(body: &[Stmt]) -> bool {
    let (mut parts, mut simple) = (0, true);
    each_stmt(body, &mut |s| {
        parts += 2;
        // Not lines that add to a list: measured to be slower several at a time.
        simple &= matches!(s.kind, StmtKind::Assign(..) | StmtKind::Set(..) | StmtKind::If(..) | StmtKind::Nothing);
        for e in s.exprs() {
            e.visit(&mut |e| {
                parts += 1;
                let big = matches!(e.kind, ExprKind::Call(..) | ExprKind::Sort(..) | ExprKind::Best { .. } | ExprKind::Convert(_));
                simple &= !big && !matches!(e.kind, ExprKind::Mixed(_) | ExprKind::Dict(_) | ExprKind::Get(..));
            });
        }
    });
    simple && parts <= 16
}

struct Loop {
    /// Where "continue" goes.
    next: Block,
    after: Block,
    left_by_break: bool,
}

/// A value that has been worked out.
#[derive(Clone, Copy)]
struct Val {
    word: Value,
    /// This value belongs to nobody else, so it must be kept or freed.
    owned: bool,
}

/// Where a local is.
#[derive(Clone, Copy)]
enum Place {
    Here(Variable),
    /// In the memory that the lines of a "try" share with what is around them.
    /// `up` says how many "try"s further out it belongs.
    Shared { offset: i32, up: usize },
    /// Only used in a "try" further in.
    Nowhere,
}

/// How many words describe a function that runs in parallel, and a loop.
const JOB_WORDS: usize = 4;
const LOOP_WORDS: usize = 9;

/// How the lines of a "try" can end. The runtime gives -1 if something failed.
const FELL_THROUGH: usize = 0;
const RETURNED: usize = 1;
const BREAK: usize = 2;
const CONTINUE: usize = 3;

struct Body<'a, 'b, 'p> {
    shared: &'a mut Shared<'p>,
    builder: FunctionBuilder<'b>,
    f: &'a Func,
    /// For each local.
    places: Vec<Place>,
    /// The "try"s these lines are in, from the outside in. It starts with 0,
    /// for the function itself.
    path: Vec<usize>,
    /// The memory shared with what is around this "try", and where the result
    /// goes in it.
    frame: Option<(Value, i32)>,
    /// Which of the ends above these lines have.
    ends: [bool; 4],
    loops: Vec<Loop>,
    /// Locals that a half-finished expression is still looking into. They
    /// can't be handed over until it is done.
    looked_at: Vec<usize>,
    is_main: bool,
    /// Making code for lines that already have some, as part of a loop.
    repeated: bool,
}

const TRUSTED: MemFlagsData = MemFlagsData::trusted();
/// The kinds of memory a program changes, which never overlap: a list's length
/// and such, what is inside lists and groups, and text.
const LIST_ITSELF: u32 = 1;
const INSIDE: u32 = 2;
const TEXT: u32 = 3;

impl<'a, 'b, 'p> Body<'a, 'b, 'p> {
    /// Begin the code for a function, or for the lines of a "try". Also gives
    /// what the function was called with.
    fn start(
        shared: &'a mut Shared<'p>,
        context: &'b mut Context,
        reused: &'b mut FunctionBuilderContext,
        f: &'a Func,
        path: Vec<usize>,
    ) -> (Self, Vec<Value>) {
        let mut builder = FunctionBuilder::new(&mut context.func, reused);
        let entry = builder.create_block();
        builder.append_block_params_for_function_params(entry);
        builder.switch_to_block(entry);
        let mut places = vec![Place::Nowhere; f.locals.len()];
        for (slot, ty) in f.locals.iter().enumerate().filter(|(slot, _)| Some(&f.homes[*slot]) == path.last()) {
            let var = builder.declare_var(machine_type(ty));
            let start = match ty {
                Type::Float => builder.ins().f64const(0.0),
                ty => builder.ins().iconst(machine_type(ty), 0),
            };
            builder.def_var(var, start);
            places[slot] = Place::Here(var);
        }
        let given = builder.block_params(entry).to_vec();
        let body = Body {
            shared,
            builder,
            f,
            places,
            path,
            frame: None,
            ends: [false; 4],
            loops: Vec::new(),
            looked_at: Vec::new(),
            is_main: false,
            repeated: false,
        };
        (body, given)
    }

    fn finish(mut self) {
        self.builder.seal_all_blocks();
        self.builder.finalize(self.shared.module.target_config());
    }
}

impl Body<'_, '_, '_> {
    fn reference(&mut self, id: FuncId) -> FuncRef {
        let func = self.shared.module.declare_func_in_func(id, self.builder.func);
        // Everything ends up in one file, so it can be called directly.
        self.builder.func.dfg.ext_funcs[func].colocated = true;
        func
    }

    fn call_runtime(&mut self, name: &str, args: &[Value]) -> Option<Value> {
        let id = self.shared.runtime.iter().find(|(n, _)| *n == name).unwrap().1;
        let func = self.reference(id);
        let call = self.builder.ins().call(func, args);
        self.builder.inst_results(call).first().copied()
    }

    /// Stop the program, naming the line, if `bad` is true.
    fn check(&mut self, bad: Value, failure: &str, line: usize) {
        let stop = self.builder.create_block();
        let fine = self.builder.create_block();
        self.builder.set_cold_block(stop);
        self.builder.ins().brif(bad, stop, &[], fine, &[]);
        self.builder.switch_to_block(stop);
        let line = self.line(line);
        self.call_runtime(failure, &[line]);
        self.builder.ins().trap(TrapCode::user(1).unwrap());
        self.builder.switch_to_block(fine);
    }

    /// A line number, for a message. It is read from data and not written into
    /// the code, so that a function that only moved keeps the same code.
    fn line(&mut self, line: usize) -> Value {
        let module = &mut self.shared.module;
        let (id, lines) = self.shared.lines.get_or_insert_with(|| {
            (module.declare_anonymous_data(false, false).expect("a new data name"), Vec::new())
        });
        let (id, at) = (*id, lines.len());
        lines.push(line as u64);
        let table = self.data(id);
        self.builder.ins().load(types::I64, TRUSTED, table, 8 * at as i32)
    }

    fn data(&mut self, id: DataId) -> Value {
        let place = self.shared.module.declare_data_in_func(id, self.builder.func);
        self.builder.ins().symbol_value(types::I64, place)
    }

    fn kind(&mut self, ty: &Type) -> Value {
        let id = self.shared.kind(ty);
        self.data(id)
    }

    fn number(&mut self, n: usize) -> Value {
        self.builder.ins().iconst(types::I64, n as i64)
    }

    // ---- owning, copying and freeing

    fn free(&mut self, word: Value, ty: &Type) {
        let kind = self.kind(ty);
        self.call_runtime("rt_free", &[word, kind]);
    }

    /// Done with a value that was only needed for a moment.
    fn release(&mut self, val: Val, ty: &Type) {
        if val.owned && ty.on_heap() {
            self.free(val.word, ty);
        }
    }

    fn copy(&mut self, word: Value, ty: &Type, line: usize) -> Value {
        if !self.repeated {
            self.shared.copies.push((line, ty.a()));
        }
        let kind = self.kind(ty);
        self.call_runtime("rt_copy", &[word, kind]).unwrap()
    }

    fn get(&mut self, slot: usize) -> Value {
        match self.places[slot] {
            Place::Here(var) => self.builder.use_var(var),
            Place::Shared { offset, .. } => {
                let (frame, _) = self.frame.expect("only a \"try\" shares its locals");
                self.builder.ins().load(machine_type(&self.f.locals[slot]), TRUSTED, frame, offset)
            }
            Place::Nowhere => unreachable!("a local of another \"try\""),
        }
    }

    fn put(&mut self, slot: usize, word: Value) {
        match self.places[slot] {
            Place::Here(var) => self.builder.def_var(var, word),
            Place::Shared { offset, .. } => {
                let (frame, _) = self.frame.expect("only a \"try\" shares its locals");
                self.builder.ins().store(TRUSTED, word, frame, offset);
            }
            Place::Nowhere => unreachable!("a local of another \"try\""),
        }
    }

    /// How many "try"s further out a local belongs that has to keep its value
    /// if something fails in here.
    fn further_out(&self, slot: Option<usize>) -> Option<usize> {
        match self.places[slot?] {
            Place::Shared { up, .. } => Some(up),
            _ => None,
        }
    }

    /// A value is about to be put in this local, or in a part of it.
    fn keep(&mut self, slot: Option<usize>, word: Value, ty: &Type) {
        if let (Some(up), true) = (self.further_out(slot), ty.on_heap()) {
            let (kind, up) = (self.kind(ty), self.number(up));
            self.call_runtime("rt_keep", &[word, kind, up]);
        }
    }

    /// Free what a local holds, and mark it as holding nothing.
    fn free_local(&mut self, slot: usize) {
        let word = self.get(slot);
        self.free(word, &self.f.locals[slot]);
        self.forget(slot);
    }

    fn forget(&mut self, slot: usize) {
        let nothing = self.builder.ins().iconst(types::I64, 0);
        self.put(slot, nothing);
    }

    /// Give a local a new value, freeing the old one.
    fn assign(&mut self, slot: usize, word: Value) {
        if self.f.owned[slot] && self.f.locals[slot].on_heap() {
            let old = self.get(slot);
            self.free(old, &self.f.locals[slot]);
            self.keep(Some(slot), word, &self.f.locals[slot]);
        }
        self.put(slot, word);
    }

    /// Free everything that belongs to these lines alone.
    fn free_all(&mut self) {
        for slot in 0..self.f.locals.len() {
            if self.f.owned[slot] && self.f.locals[slot].on_heap() && matches!(self.places[slot], Place::Here(_)) {
                let word = self.get(slot);
                self.free(word, &self.f.locals[slot]);
            }
        }
    }

    /// End the lines of a "try".
    fn end(&mut self, how: usize) {
        self.ends[how] = true;
        self.free_all();
        let how = self.number(how);
        self.builder.ins().return_(&[how]);
    }

    /// Return from the function, freeing everything it still owns.
    fn leave(&mut self, value: Option<Value>) {
        if let Some((frame, result)) = self.frame {
            if let Some(value) = value {
                self.builder.ins().store(TRUSTED, value, frame, result);
            }
            return self.end(RETURNED);
        }
        self.free_all();
        if self.is_main {
            self.call_runtime("rt_finish", &[]);
            let zero = self.builder.ins().iconst(types::I32, 0);
            self.builder.ins().return_(&[zero]);
        } else {
            let value: Vec<Value> = value.into_iter().collect();
            self.builder.ins().return_(&value);
        }
    }

    /// Hand over a local's value, if this is the last time it is read.
    fn take(&mut self, expr: &Expr) -> Option<Value> {
        let ExprKind::Local { slot, last: true } = expr.kind else { return None };
        if !self.f.owned[slot] || !expr.ty.on_heap() || self.looked_at.contains(&slot) {
            return None;
        }
        let word = self.get(slot);
        self.forget(slot);
        Some(word)
    }

    /// A value to keep: handed over if possible, copied if not.
    fn own(&mut self, expr: &Expr) -> Value {
        if let Some(word) = self.take(expr) {
            return word;
        }
        let val = self.look(expr);
        if val.owned || !expr.ty.on_heap() { val.word } else { self.copy(val.word, &expr.ty, expr.line) }
    }

    /// Work out several values that are needed at the same time. `keep` says
    /// which of them will be kept. Finish with `done`.
    fn several(&mut self, exprs: &[&Expr], keep: impl Fn(usize) -> bool) -> Vec<Val> {
        let before = self.looked_at.len();
        let mut vals = Vec::new();
        for (i, expr) in exprs.iter().enumerate() {
            // Taking an item off a list could free what this one looks into.
            let disturbed = expr.ty.on_heap() && expr.root().is_some() && exprs[i + 1..].iter().any(|e| e.pops());
            if keep(i) || disturbed {
                vals.push(Val { word: self.own(expr), owned: true });
            } else {
                vals.push(self.look(expr));
                if expr.ty.on_heap() {
                    self.looked_at.extend(expr.root());
                }
            }
        }
        self.looked_at.truncate(before);
        vals
    }

    fn done(&mut self, exprs: &[&Expr], vals: &[Val]) {
        for (expr, val) in exprs.iter().zip(vals) {
            self.release(*val, &expr.ty);
        }
    }

    // ---- values in lists and records are always one 64-bit word

    fn to_word(&mut self, value: Value, ty: &Type) -> Value {
        match ty {
            Type::Float => self.builder.ins().bitcast(types::I64, MemFlagsData::new(), value),
            Type::Bool => self.builder.ins().uextend(types::I64, value),
            _ => value,
        }
    }

    fn from_word(&mut self, word: Value, ty: &Type) -> Value {
        match ty {
            Type::Float => self.builder.ins().bitcast(F, MemFlagsData::new(), word),
            Type::Bool => self.builder.ins().ireduce(B, word),
            _ => word,
        }
    }

    fn load(&mut self, address: Value, offset: i32, ty: &Type) -> Value {
        let flags = self.memory(INSIDE);
        self.builder.ins().load(machine_type(ty), flags, address, offset)
    }

    fn store(&mut self, value: Value, ty: &Type, address: Value, offset: i32) {
        let word = self.to_word(value, ty);
        let flags = self.memory(INSIDE);
        self.builder.ins().store(flags, word, address, offset);
    }

    /// Read one of a list's own numbers: its length, room or where its items are.
    fn list_part(&mut self, list: Value, part: i32) -> Value {
        let flags = self.memory(LIST_ITSELF);
        self.builder.ins().load(types::I64, flags, list, part)
    }

    /// Tell Cranelift which memory this is, so that it knows that changing an
    /// item can't change the length of a list, and need not read it again.
    fn memory(&mut self, what: u32) -> MemFlagsData {
        let region = self.builder.func.dfg.alias_regions.insert(AliasRegionData { user_id: what, description: "".into() });
        TRUSTED.with_alias_region(Some(region))
    }

    /// Where an item of a list is. Stops the program if there is no such item.
    fn item_address(&mut self, list: Value, index: Value, line: usize) -> Value {
        let len = self.list_part(list, LIST_LEN);
        let unusual = self.builder.create_block();
        let stop = self.builder.create_block();
        let fine = self.builder.create_block();
        let at = self.builder.append_block_param(fine, types::I64);
        self.builder.set_cold_block(unusual);
        self.builder.set_cold_block(stop);
        let outside = self.builder.ins().icmp(IntCC::UnsignedGreaterThanOrEqual, index, len);
        self.builder.ins().brif(outside, unusual, &[], fine, &[index.into()]);
        // Negative positions count from the end.
        self.builder.switch_to_block(unusual);
        let from_end = self.builder.ins().iadd(index, len);
        let outside = self.builder.ins().icmp(IntCC::UnsignedGreaterThanOrEqual, from_end, len);
        self.builder.ins().brif(outside, stop, &[], fine, &[from_end.into()]);
        self.builder.switch_to_block(stop);
        let line = self.line(line);
        self.call_runtime("rt_fail_position", &[line, index, len]);
        self.builder.ins().trap(TrapCode::user(1).unwrap());
        self.builder.switch_to_block(fine);
        self.address_at(list, at)
    }

    fn address_at(&mut self, list: Value, at: Value) -> Value {
        let data = self.list_part(list, LIST_DATA);
        self.address_in(data, at)
    }

    fn address_in(&mut self, data: Value, at: Value) -> Value {
        let offset = self.builder.ins().ishl_imm_u(at, 3);
        self.builder.ins().iadd(data, offset)
    }

    /// Put an item at the end of a list. Only asks the runtime when there is no room.
    fn add_to_list(&mut self, list: Value, item: Value) {
        let len = self.list_part(list, LIST_LEN);
        let room = self.list_part(list, LIST_ROOM);
        let quick = self.builder.create_block();
        let slow = self.builder.create_block();
        let after = self.builder.create_block();
        self.builder.set_cold_block(slow);
        let fits = self.builder.ins().icmp(IntCC::UnsignedLessThan, len, room);
        self.builder.ins().brif(fits, quick, &[], slow, &[]);
        self.builder.switch_to_block(quick);
        let address = self.address_at(list, len);
        let flags = self.memory(INSIDE);
        self.builder.ins().store(flags, item, address, 0);
        let more = self.builder.ins().iadd_imm_s(len, 1);
        let flags = self.memory(LIST_ITSELF);
        self.builder.ins().store(flags, more, list, LIST_LEN);
        self.builder.ins().jump(after, &[]);
        self.builder.switch_to_block(slow);
        self.call_runtime("rt_list_add", &[list, item]);
        self.builder.ins().jump(after, &[]);
        self.builder.switch_to_block(after);
    }

    // ---- statements

    /// Returns true if control never gets past these statements.
    fn block(&mut self, body: &[Stmt]) -> bool {
        body.iter().any(|s| {
            let ends = self.stmt(s);
            if !ends {
                for slot in &s.drops {
                    self.free_local(*slot);
                }
            }
            ends
        })
    }

    /// Work out a condition.
    fn test(&mut self, cond: &Expr) -> Value {
        self.look(cond).word
    }

    fn stmt(&mut self, stmt: &Stmt) -> bool {
        match &stmt.kind {
            StmtKind::Nothing => {}
            StmtKind::Share(index, value) => {
                let val = self.look(value);
                let word = self.to_word(val.word, &value.ty);
                let place = self.data(self.shared.constants[*index]);
                self.builder.ins().store(TRUSTED, word, place, 0);
                self.release(val, &value.ty);
            }
            StmtKind::Tests => {
                let program = self.shared.program;
                for (name, index) in program.tests.iter().flatten() {
                    let (name, func) = (self.shared.text(name), self.reference(self.shared.funcs[*index]));
                    let inputs = [self.data(name), self.builder.ins().func_addr(I, func)];
                    self.call_runtime("rt_test", &inputs);
                }
            }
            StmtKind::Assign(slot, value) => {
                if !self.join_in_place(*slot, value) {
                    let word = self.own(value);
                    self.assign(*slot, word);
                }
            }
            StmtKind::Set(place, value) => {
                let word = self.own(value);
                if let ExprKind::Index(dict, dict_key) = &place.kind {
                    if let Type::Dict(..) = dict.ty {
                        let (whole, mut key) = self.list_and_position(place);
                        let root = place.root();
                        if self.further_out(root).is_some() && dict_key.ty.on_heap() {
                            if !key.owned {
                                key = Val { word: self.copy(key.word, &dict_key.ty, place.line), owned: true };
                            }
                            self.keep(root, key.word, &dict_key.ty);
                        }
                        self.keep(root, word, &place.ty);
                        let address = self.dict_place(whole.word, key, &dict.ty);
                        self.replace(word, &place.ty, address);
                        return false;
                    }
                }
                let address = match &place.kind {
                    ExprKind::Field(base, index) => {
                        let base = self.look(base).word;
                        self.builder.ins().iadd_imm_s(base, 8 * *index as i64)
                    }
                    ExprKind::Index(..) => {
                        let (list, Val { word: at, .. }) = self.list_and_position(place);
                        if place.proof.fits { self.address_at(list.word, at) } else { self.item_address(list.word, at, place.line) }
                    }
                    _ => unreachable!("only a field or an item can be set"),
                };
                self.keep(place.root(), word, &place.ty);
                self.replace(word, &place.ty, address);
            }
            StmtKind::Insert(list, at, value) => {
                let item = self.own(value);
                let item = self.to_word(item, &value.ty);
                let at = self.look(at).word;
                let whole = self.look(list).word;
                self.keep(list.root(), item, &value.ty);
                self.call_runtime("rt_list_insert", &[whole, at, item]);
            }
            StmtKind::Add(list, value) => {
                let item = self.own(value);
                let item = self.to_word(item, &value.ty);
                let whole = self.look(list).word;
                self.keep(list.root(), item, &value.ty);
                self.add_to_list(whole, item);
            }
            StmtKind::Expr(expr) => {
                if let Some(val) = self.expr(expr) {
                    self.release(val, &expr.ty);
                }
            }
            StmtKind::Print(args, end) => {
                // Work out every value first, so that printing done by a
                // function among them does not land in the middle of this line.
                let all: Vec<&Expr> = args.iter().chain(end).collect();
                let vals = self.several(&all, |_| false);
                for (i, (arg, val)) in args.iter().zip(&vals).enumerate() {
                    if i > 0 {
                        self.call_runtime("rt_print_space", &[]);
                    }
                    let name = match arg.ty {
                        Type::Int => "rt_print_int",
                        Type::Float => "rt_print_float",
                        Type::Bool => "rt_print_bool",
                        Type::Str => "rt_print_str",
                        _ => {
                            let kind = self.kind(&arg.ty);
                            self.call_runtime("rt_print_value", &[val.word, kind]);
                            continue;
                        }
                    };
                    self.call_runtime(name, &[val.word]);
                }
                match end {
                    Some(_) => self.call_runtime("rt_print_str", &[vals[args.len()].word]),
                    None => self.call_runtime("rt_print_line", &[]),
                };
                self.done(&all, &vals);
            }
            StmtKind::Return(value) => {
                let value = value.as_ref().map(|v| self.own(v));
                self.leave(value);
                return true;
            }
            StmtKind::Break => {
                self.leave_loop(BREAK);
                return true;
            }
            StmtKind::Continue => {
                self.leave_loop(CONTINUE);
                return true;
            }
            StmtKind::Try(t) => return self.try_lines(t),
            StmtKind::Parallel(p) => self.parallel(p, stmt),
            StmtKind::If(cond, then, other) => {
                let cond = self.test(cond);
                let yes = self.builder.create_block();
                let no = self.builder.create_block();
                let after = self.builder.create_block();
                self.builder.ins().brif(cond, yes, &[], no, &[]);
                let mut reaches_after = false;
                for (block, body) in [(yes, then), (no, other)] {
                    self.builder.switch_to_block(block);
                    if !self.block(body) {
                        self.builder.ins().jump(after, &[]);
                        reaches_after = true;
                    }
                }
                if !reaches_after {
                    return true;
                }
                self.builder.switch_to_block(after);
            }
            StmtKind::While(cond, body) => {
                let top = self.builder.create_block();
                let inside = self.builder.create_block();
                let after = self.builder.create_block();
                let forever = matches!(cond.kind, ExprKind::Bool(true));
                self.builder.ins().jump(top, &[]);
                self.builder.switch_to_block(top);
                if forever {
                    self.builder.ins().jump(inside, &[]);
                } else {
                    let cond = self.test(cond);
                    self.builder.ins().brif(cond, inside, &[], after, &[]);
                }
                self.builder.switch_to_block(inside);
                if !forever && is_simple(cond) {
                    // Testing again at the bottom takes one jump each time round instead of two.
                    let bottom = self.builder.create_block();
                    self.loop_body(body, bottom, after);
                    self.builder.switch_to_block(bottom);
                    let again = self.test(cond);
                    self.builder.ins().brif(again, inside, &[], after, &[]);
                } else if !self.loop_body(body, top, after) && forever {
                    return true;
                }
                self.builder.switch_to_block(after);
            }
            StmtKind::Range { slot, start, end, step: Some(step), body } => {
                let [first, last, by] = [start, end, step].map(|part| self.look(part).word);
                let line = self.line(step.line);
                let rounds = self.call_runtime("rt_range_len", &[first, last, by, line]).unwrap();
                let zero = self.number(0);
                self.count(zero, rounds, is_small(body), |b, at, next, after| {
                    // What goes over the edge here comes back when added.
                    let far = match step.kind {
                        ExprKind::Int(step) => b.builder.ins().imul_imm_s(at, step),
                        _ => b.builder.ins().imul(at, by),
                    };
                    let value = b.builder.ins().iadd(first, far);
                    b.put(*slot, value);
                    b.loop_body(body, next, after);
                });
            }
            StmtKind::Range { slot, start, end, step: None, body } => {
                let start = self.look(start).word;
                let end = self.look(end).word;
                self.count(start, end, is_small(body), |b, at, next, after| {
                    b.put(*slot, at);
                    b.loop_body(body, next, after);
                });
            }
            StmtKind::For(l) => {
                let list = if l.own_list {
                    let word = self.own(&l.over);
                    self.assign(l.holder, word);
                    word
                } else {
                    self.look(&l.over).word
                };
                let zero = self.number(0);
                // own.rs made sure that this list does not change inside the loop.
                let is_dict = matches!(l.over.ty, Type::Dict(..));
                let (len, data) = if is_dict { (DICT_USED, DICT_ENTRIES) } else { (LIST_LEN, LIST_DATA) };
                let len = self.list_part(list, len);
                let data = self.list_part(list, data);
                self.count(zero, len, !is_dict && is_small(&l.body), |b, at, next, after| {
                    let address = if is_dict {
                        let offset = b.builder.ins().imul_imm_s(at, ENTRY_SIZE);
                        let address = b.builder.ins().iadd(data, offset);
                        // Not one that was taken out.
                        let there = b.load(address, 0, &Type::Int);
                        let inside = b.builder.create_block();
                        b.builder.ins().brif(there, inside, &[], next, &[]);
                        b.builder.switch_to_block(inside);
                        address
                    } else {
                        b.address_in(data, at)
                    };
                    for (slot, part) in &l.slots {
                        let ty = &b.f.locals[*slot];
                        let offset = match part {
                            Part::Position => {
                                b.assign(*slot, at);
                                continue;
                            }
                            Part::Item => 0,
                            Part::Key => ENTRY_KEY,
                            Part::Value => ENTRY_VALUE,
                        };
                        let mut word = b.load(address, offset, ty);
                        if b.f.owned[*slot] && ty.on_heap() {
                            word = b.copy(word, ty, l.over.line);
                        }
                        b.assign(*slot, word);
                    }
                    b.loop_body(&l.body, next, after);
                });
            }
        }
        false
    }

    /// "break" or "continue".
    fn leave_loop(&mut self, how: usize) {
        let Some(current) = self.loops.last_mut() else {
            // The loop is around the "try" these lines are in.
            return self.end(how);
        };
        current.left_by_break |= how == BREAK;
        let to = if how == BREAK { current.after } else { current.next };
        self.builder.ins().jump(to, &[]);
    }

    /// Make a function of the lines of a "try", for the runtime to call. It
    /// gets the address of the locals it shares with these lines; after those
    /// come its result and what went wrong. Says how the lines can end.
    fn try_function(&mut self, t: &Try) -> (FuncId, [bool; 4]) {
        let sig = signature(&self.shared.module, &[I], Some(I));
        let id = self.shared.module.declare_anonymous_function(&sig).expect("a new function");
        let mut context = self.shared.module.make_context();
        context.func.signature = sig;
        let mut reused = FunctionBuilderContext::new();
        let path = self.path.iter().copied().chain([t.id]).collect();
        let (mut body, given) = Body::start(&mut *self.shared, &mut context, &mut reused, self.f, path);
        for (i, slot) in t.shared.iter().enumerate() {
            let home = body.path.iter().position(|id| *id == self.f.homes[*slot]).expect("shared with a \"try\" around it");
            body.places[*slot] = Place::Shared { offset: 8 * i as i32, up: body.path.len() - 1 - home };
        }
        body.frame = Some((given[0], 8 * t.shared.len() as i32));
        if !body.block(&t.body) {
            body.end(FELL_THROUGH);
        }
        let ends = body.ends;
        body.finish();
        self.shared.tries.push((id, context));
        (id, ends)
    }

    fn try_lines(&mut self, t: &Try) -> bool {
        let (id, ends) = self.try_function(t);
        let result = 8 * t.shared.len() as i32;
        let room = StackSlotData::new(StackSlotKind::ExplicitSlot, result as u32 + 16, 3);
        let room = self.builder.create_sized_stack_slot(room);
        let frame = self.builder.ins().stack_addr(I, room, 0);
        for (i, slot) in t.shared.iter().enumerate() {
            let word = self.get(*slot);
            self.builder.ins().store(TRUSTED, word, frame, 8 * i as i32);
        }
        let lines = self.reference(id);
        let lines = self.builder.ins().func_addr(I, lines);
        let why = if t.why.is_some() { self.builder.ins().iadd_imm_s(frame, i64::from(result) + 8) } else { self.number(0) };
        let how = self.call_runtime("rt_try", &[lines, frame, why]).unwrap();
        for (i, slot) in t.shared.iter().enumerate() {
            let word = self.builder.ins().load(machine_type(&self.f.locals[*slot]), TRUSTED, frame, 8 * i as i32);
            self.put(*slot, word);
        }

        let after = self.builder.create_block();
        let failed = self.builder.create_block();
        let worked = self.builder.create_block();
        let bad = self.builder.ins().icmp_imm_s(IntCC::SignedLessThan, how, 0);
        self.builder.ins().brif(bad, failed, &[], worked, &[]);
        self.builder.switch_to_block(worked);
        for end in [RETURNED, BREAK, CONTINUE].into_iter().filter(|end| ends[*end]) {
            let yes = self.builder.create_block();
            let no = self.builder.create_block();
            let this = self.builder.ins().icmp_imm_s(IntCC::Equal, how, end as i64);
            self.builder.ins().brif(this, yes, &[], no, &[]);
            self.builder.switch_to_block(yes);
            if end == RETURNED {
                let ty = self.f.returns.as_ref().map(machine_type);
                let value = ty.map(|ty| self.builder.ins().load(ty, TRUSTED, frame, result));
                self.leave(value);
            } else {
                self.leave_loop(end);
            }
            self.builder.switch_to_block(no);
        }
        if ends[FELL_THROUGH] {
            self.builder.ins().jump(after, &[]);
        } else {
            self.builder.ins().trap(TrapCode::user(1).unwrap());
        }

        self.builder.switch_to_block(failed);
        if let Some(slot) = t.why {
            let word = self.builder.ins().load(I, TRUSTED, frame, result + 8);
            self.assign(slot, word);
        }
        let ended = self.block(&t.handler);
        if !ended {
            self.builder.ins().jump(after, &[]);
        }
        if ended && !ends[FELL_THROUGH] {
            return true;
        }
        self.builder.switch_to_block(after);
        false
    }

    /// Have the runtime call functions at the same time. What it has to know is
    /// put on the stack. Must match runtime/parallel.rs.
    fn parallel(&mut self, p: &Parallel, stmt: &Stmt) {
        let exprs = stmt.exprs();
        let vals = self.several(&exprs, |_| false);
        // Room for the description of each job, all inputs, all results, and
        // for a loop also the types of the results.
        let (inputs, results) = (p.jobs.iter().map(|job| job.inputs.len()).sum::<usize>(), p.results().count());
        let first_input = if p.over.is_some() { LOOP_WORDS } else { JOB_WORDS * p.jobs.len() };
        let (first_result, first_kind) = (first_input + inputs, first_input + inputs + results);
        let words = first_kind + if p.over.is_some() { results } else { 0 };
        let room = StackSlotData::new(StackSlotKind::ExplicitSlot, 8 * words as u32, 3);
        let room = self.builder.create_sized_stack_slot(room);
        let frame = self.builder.ins().stack_addr(I, room, 0);
        let write = |b: &mut Self, at: usize, word: Value| {
            b.builder.ins().store(TRUSTED, word, frame, 8 * at as i32);
        };
        for (i, (expr, val)) in exprs.iter().zip(&vals).take(inputs).enumerate() {
            let word = self.to_word(val.word, &expr.ty);
            write(self, first_input + i, word);
        }
        let (mut input, mut result) = (first_input, first_result);
        for (i, job) in p.jobs.iter().enumerate() {
            let run = self.reference(self.shared.funcs[job.func]);
            let run = self.builder.ins().func_addr(I, run);
            let inputs_at = self.builder.ins().iadd_imm_s(frame, 8 * input as i64);
            let results_at = self.builder.ins().iadd_imm_s(frame, 8 * result as i64);
            let count = self.number(job.results.len());
            for (j, word) in [run, inputs_at, results_at, count].into_iter().enumerate() {
                write(self, JOB_WORDS * i + j, word);
            }
            input += job.inputs.len();
            result += job.results.len();
        }
        let count = self.number(p.jobs.len());
        match &p.over {
            None => {
                self.call_runtime("rt_parallel", &[frame, count]);
            }
            Some(over) => {
                let zero = self.number(0);
                let (list, start, end) = match over {
                    Over::List(_) => (vals[inputs].word, zero, zero),
                    Over::Range(..) => (zero, vals[inputs].word, vals[inputs + 1].word),
                };
                let kinds_at = self.builder.ins().iadd_imm_s(frame, 8 * first_kind as i64);
                let input_count = self.number(inputs);
                for (j, word) in [input_count, kinds_at, list, start, end].into_iter().enumerate() {
                    write(self, JOB_WORDS + j, word);
                }
                for (i, slot) in p.results().enumerate() {
                    let kind = self.kind(&self.f.locals[slot]);
                    write(self, first_kind + i, kind);
                }
                let line = self.line(stmt.line);
                self.call_runtime("rt_parallel_for", &[frame, line]);
            }
        }
        for (i, slot) in p.results().enumerate() {
            let word = self.load(frame, 8 * (first_result + i) as i32, &self.f.locals[slot]);
            self.assign(slot, word);
        }
        self.done(&exprs, &vals);
    }

    /// name = name + ..., where the name belongs outside the "try" these lines
    /// are in. It has to keep its value if working out the rest fails, so that
    /// comes first. After it nothing can fail, so there is no need for a copy.
    fn join_in_place(&mut self, slot: usize, value: &Expr) -> bool {
        let ty = &self.f.locals[slot];
        if !matches!(ty, Type::Str | Type::List(_)) || !self.f.owned[slot] || self.further_out(Some(slot)).is_none() {
            return false;
        }
        let (mut first, mut more) = (value, Vec::new());
        while let ExprKind::Binary(BinOp::Add, a, b) = &first.kind {
            more.push(&**b);
            first = a;
        }
        if first.root() != Some(slot) || !matches!(first.kind, ExprKind::Local { .. }) || more.is_empty() || value.pops() {
            return false;
        }
        more.reverse();
        let holds_heap = matches!(ty, Type::List(of) if of.on_heap());
        let vals = self.several(&more, |i| holds_heap || more[i].root() == Some(slot));
        let mut word = self.get(slot);
        for (expr, val) in more.iter().zip(&vals) {
            if let Type::List(of) = ty {
                if holds_heap {
                    self.keep(Some(slot), val.word, ty);
                }
                let kind = self.kind(of);
                let used_up = self.builder.ins().iconst(B, i64::from(val.owned));
                self.call_runtime("rt_list_extend", &[word, val.word, kind, used_up]);
                continue;
            }
            word = match &expr.kind {
                ExprKind::Str(text) if (1..=16).contains(&text.len()) => self.add_short(word, text),
                _ => {
                    let used_up = self.builder.ins().iconst(B, 1);
                    let joined = self.call_runtime("rt_str_join", &[word, val.word, used_up]).unwrap();
                    self.release(*val, ty);
                    joined
                }
            };
        }
        if *ty == Type::Str {
            self.keep(Some(slot), word, ty);
            self.put(slot, word);
        }
        true
    }

    /// Fill in the inside of a loop. Returns true if a "break" leaves it.
    fn loop_body(&mut self, body: &[Stmt], next: Block, after: Block) -> bool {
        self.loops.push(Loop { next, after, left_by_break: false });
        if !self.block(body) {
            self.builder.ins().jump(next, &[]);
        }
        self.loops.pop().unwrap().left_by_break
    }

    /// A loop that counts from `start` up to, but not including, `end`. For a
    /// small body it takes four steps at a time while there are that many left.
    fn count(&mut self, start: Value, end: Value, small: bool, inside: impl Fn(&mut Self, Value, Block, Block)) {
        const STEPS: i64 = 4;
        let enter = self.builder.create_block();
        let one = self.builder.create_block();
        let at_one = self.builder.append_block_param(one, types::I64);
        let after = self.builder.create_block();
        let any = self.builder.ins().icmp(IntCC::SignedLessThan, start, end);
        self.builder.ins().brif(any, enter, &[], after, &[]);
        self.builder.switch_to_block(enter);
        if small {
            let four = self.builder.create_block();
            let at_four = self.builder.append_block_param(four, types::I64);
            let rest = self.builder.create_block();
            let at_rest = self.builder.append_block_param(rest, types::I64);
            // `start` is below `end`, so this can't be negative, and as an
            // unsigned number it always fits.
            let enough = |b: &mut Self, at: Value| {
                let left = b.builder.ins().isub(end, at);
                b.builder.ins().icmp_imm_u(IntCC::UnsignedGreaterThanOrEqual, left, STEPS)
            };
            let first = enough(self, start);
            self.builder.ins().brif(first, four, &[start.into()], one, &[start.into()]);
            self.builder.switch_to_block(four);
            for step in 0..STEPS {
                let at = if step == 0 { at_four } else { self.builder.ins().iadd_imm_s(at_four, step) };
                let next = self.builder.create_block();
                inside(self, at, next, after);
                self.builder.switch_to_block(next);
                self.repeated = true;
            }
            let up = self.builder.ins().iadd_imm_s(at_four, STEPS);
            let again = enough(self, up);
            self.builder.ins().brif(again, four, &[up.into()], rest, &[up.into()]);
            self.builder.switch_to_block(rest);
            let more = self.builder.ins().icmp(IntCC::SignedLessThan, at_rest, end);
            self.builder.ins().brif(more, one, &[at_rest.into()], after, &[]);
        } else {
            self.builder.ins().jump(one, &[start.into()]);
        }
        self.builder.switch_to_block(one);
        let next = self.builder.create_block();
        inside(self, at_one, next, after);
        self.repeated = false;
        self.builder.switch_to_block(next);
        // Cannot overflow: there was still something above it. Testing at the
        // bottom takes one jump each time round instead of two.
        let up = self.builder.ins().iadd_imm_s(at_one, 1);
        let again = self.builder.ins().icmp(IntCC::SignedLessThan, up, end);
        self.builder.ins().brif(again, one, &[up.into()], after, &[]);
        self.builder.switch_to_block(after);
    }

    /// Put a value where there may already be one, which is freed.
    fn replace(&mut self, word: Value, ty: &Type, address: Value) {
        let old = ty.on_heap().then(|| self.load(address, 0, ty));
        self.store(word, ty, address, 0);
        if let Some(old) = old {
            self.free(old, ty);
        }
    }

    /// Where the value for a key goes in a dict, which gets that key if it
    /// did not have it.
    fn dict_place(&mut self, dict: Value, key: Val, ty: &Type) -> Value {
        let kind = self.kind(ty);
        let used_up = self.builder.ins().iconst(B, i64::from(key.owned));
        self.call_runtime("rt_dict_place", &[dict, key.word, kind, used_up]).unwrap()
    }

    // ---- expressions

    /// A list and the position in it, for list[position], or a dict and a key.
    fn list_and_position(&mut self, expr: &Expr) -> (Val, Val) {
        let ExprKind::Index(base, index) = &expr.kind else { unreachable!("not list[position]") };
        // The same order as `Expr::parts`.
        if index.pops() {
            let at = self.look(index);
            return (self.look(base), at);
        }
        let list = self.look(base);
        let before = self.looked_at.len();
        self.looked_at.extend(base.root());
        let at = self.look(index);
        self.looked_at.truncate(before);
        (list, at)
    }

    /// Take one part out of a value that is thrown away afterwards, or look
    /// at it where it is.
    fn part(&mut self, whole: Val, whole_ty: &Type, address: Value, offset: i32, ty: &Type, line: usize) -> Val {
        let word = self.load(address, offset, ty);
        if !whole.owned {
            return Val { word, owned: false };
        }
        let word = if ty.on_heap() { self.copy(word, ty, line) } else { word };
        self.release(whole, whole_ty);
        Val { word, owned: true }
    }

    fn look(&mut self, expr: &Expr) -> Val {
        self.expr(expr).expect("the checker allows only values here")
    }

    fn expr(&mut self, expr: &Expr) -> Option<Val> {
        let line = expr.line;
        // Most expressions make something new, which belongs to nobody yet.
        let mut owned = true;
        let word = match &expr.kind {
            ExprKind::Int(n) => self.builder.ins().iconst(types::I64, *n),
            ExprKind::Float(n) => self.builder.ins().f64const(*n),
            ExprKind::Bool(b) => self.builder.ins().iconst(types::I8, i64::from(*b)),
            ExprKind::Str(text) => {
                let id = self.shared.text(text);
                self.data(id)
            }
            ExprKind::Local { slot, .. } => {
                owned = false;
                self.get(*slot)
            }
            ExprKind::Constant(index) => {
                owned = false;
                let place = self.data(self.shared.constants[*index]);
                self.builder.ins().load(machine_type(&expr.ty), TRUSTED, place, 0)
            }
            ExprKind::Neg(inner) => {
                let value = self.look(inner).word;
                if expr.ty == Type::Float {
                    self.builder.ins().fneg(value)
                } else {
                    if expr.proof.fits {
                        return Some(Val { word: self.builder.ins().ineg(value), owned });
                    }
                    let zero = self.builder.ins().iconst(types::I64, 0);
                    let (result, over) = self.builder.ins().ssub_overflow(zero, value);
                    self.check(over, "rt_fail_overflow", line);
                    result
                }
            }
            ExprKind::Not(inner) => {
                let value = self.look(inner).word;
                self.builder.ins().bxor_imm_u(value, 1)
            }
            ExprKind::And(a, b) | ExprKind::Or(a, b) => {
                let is_and = matches!(expr.kind, ExprKind::And(..));
                let left = self.look(a).word;
                let right_side = self.builder.create_block();
                let after = self.builder.create_block();
                let result = self.builder.append_block_param(after, types::I8);
                // The right side runs only if the left one has not decided it.
                if is_and {
                    self.builder.ins().brif(left, right_side, &[], after, &[left.into()]);
                } else {
                    self.builder.ins().brif(left, after, &[left.into()], right_side, &[]);
                }
                self.builder.switch_to_block(right_side);
                let right = self.look(b).word;
                self.builder.ins().jump(after, &[right.into()]);
                self.builder.switch_to_block(after);
                result
            }
            ExprKind::Binary(BinOp::Add, a, b) if expr.ty == Type::Str => {
                // The left text is used up if it can be, so that adding to a
                // text over and over does not copy it each time.
                let left = match self.take(a) {
                    Some(word) => Val { word, owned: true },
                    None if b.pops() => Val { word: self.own(a), owned: true },
                    None => self.look(a),
                };
                if let (true, ExprKind::Str(more)) = (left.owned, &b.kind) {
                    if (1..=16).contains(&more.len()) {
                        return Some(Val { word: self.add_short(left.word, more), owned });
                    }
                }
                let before = self.looked_at.len();
                if !left.owned {
                    self.looked_at.extend(a.root());
                }
                let right = self.look(b);
                self.looked_at.truncate(before);
                let used_up = self.builder.ins().iconst(types::I8, i64::from(left.owned));
                let joined = self.call_runtime("rt_str_join", &[left.word, right.word, used_up]).unwrap();
                self.release(right, &b.ty);
                joined
            }
            ExprKind::Binary(BinOp::Add, a, b) if matches!(expr.ty, Type::List(_)) => {
                let Type::List(of) = &expr.ty else { unreachable!("looked at above") };
                let list = self.own(a);
                let more = match self.take(b) {
                    Some(word) => Val { word, owned: true },
                    None => self.look(b),
                };
                if of.on_heap() && !more.owned && !self.repeated {
                    self.shared.copies.push((line, expr.ty.a()));
                }
                let kind = self.kind(of);
                let used_up = self.builder.ins().iconst(B, i64::from(more.owned));
                self.call_runtime("rt_list_extend", &[list, more.word, kind, used_up]);
                list
            }
            ExprKind::Binary(op, a, b) => {
                let exprs: [&Expr; 2] = [a, b];
                let vals = self.several(&exprs, |_| false);
                let (left, right) = (vals[0].word, vals[1].word);
                match &a.ty {
                    Type::Float => self.float_op(*op, left, right, line),
                    Type::Int if expr.proof.fits => self.sure_op(*op, left, right, expr.proof.not_negative),
                    Type::Int | Type::Bool => self.int_op(*op, left, right, line),
                    ty => {
                        let result = if matches!(op, BinOp::Eq | BinOp::Ne) {
                            let same = if *ty == Type::Str {
                                self.call_runtime("rt_str_eq", &[left, right]).unwrap()
                            } else {
                                let kind = self.kind(ty);
                                self.call_runtime("rt_same", &[left, right, kind]).unwrap()
                            };
                            if *op == BinOp::Eq { same } else { self.builder.ins().bxor_imm_u(same, 1) }
                        } else {
                            let order = self.call_runtime("rt_str_cmp", &[left, right]).unwrap();
                            let zero = self.number(0);
                            self.int_op(*op, order, zero, line)
                        };
                        self.done(&exprs, &vals);
                        result
                    }
                }
            }
            ExprKind::Convert(inner) => {
                let val = self.look(inner);
                let line = self.line(line);
                let value = val.word;
                let result = match (&inner.ty, &expr.ty) {
                    (Type::Int, Type::Float) => self.builder.ins().fcvt_from_sint(types::F64, value),
                    (Type::Float, Type::Int) => self.call_runtime("rt_float_to_int", &[value, line]).unwrap(),
                    (Type::Int, Type::Str) => self.call_runtime("rt_int_to_str", &[value]).unwrap(),
                    (Type::Float, Type::Str) => self.call_runtime("rt_float_to_str", &[value]).unwrap(),
                    (Type::Bool, Type::Str) => self.call_runtime("rt_bool_to_str", &[value]).unwrap(),
                    (Type::Str, Type::Int) => self.call_runtime("rt_str_to_int", &[value, line]).unwrap(),
                    (Type::Str, Type::Float) => self.call_runtime("rt_str_to_float", &[value, line]).unwrap(),
                    (from, Type::Str) => {
                        let kind = self.kind(from);
                        self.call_runtime("rt_json_write", &[value, kind, line]).unwrap()
                    }
                    (Type::Str, to) => {
                        let kind = self.kind(to);
                        self.call_runtime("rt_json_read", &[value, kind, line]).unwrap()
                    }
                    (from, to) => unreachable!("{} to {}", from.name(), to.name()),
                };
                self.release(val, &inner.ty);
                result
            }
            ExprKind::Call(index, args) => {
                let index = *index;
                let args: Vec<&Expr> = args.iter().collect();
                let program = self.shared.program;
                let modes = &program.funcs[index].owned;
                let kept = |i: usize| modes[i] && args[i].ty.on_heap();
                let vals = self.several(&args, kept);
                let words: Vec<Value> = vals.iter().map(|v| v.word).collect();
                let func = self.reference(self.shared.funcs[index]);
                let call = self.builder.ins().call(func, &words);
                let result = self.builder.inst_results(call).first().copied();
                for (i, (arg, val)) in args.iter().zip(&vals).enumerate() {
                    if !kept(i) {
                        self.release(*val, &arg.ty);
                    }
                }
                result?
            }
            ExprKind::List(items) => {
                let exprs: Vec<&Expr> = items.iter().collect();
                let vals = self.several(&exprs, |_| true);
                let room = self.number(items.len());
                let list = self.call_runtime("rt_list_new", &[room]).unwrap();
                if !items.is_empty() {
                    let data = self.list_part(list, LIST_DATA);
                    for (i, (item, val)) in items.iter().zip(vals).enumerate() {
                        self.store(val.word, &item.ty, data, 8 * i as i32);
                    }
                    let flags = self.memory(LIST_ITSELF);
                    self.builder.ins().store(flags, room, list, LIST_LEN);
                }
                list
            }
            ExprKind::Record(fields) => {
                let exprs: Vec<&Expr> = fields.iter().collect();
                let vals = self.several(&exprs, |_| true);
                let count = self.number(fields.len());
                let record = self.call_runtime("rt_record_new", &[count]).unwrap();
                for (i, (field, val)) in fields.iter().zip(vals).enumerate() {
                    self.store(val.word, &field.ty, record, 8 * i as i32);
                }
                record
            }
            ExprKind::Field(base, index) => {
                let whole = self.look(base);
                return Some(self.part(whole, &base.ty, whole.word, 8 * *index as i32, &expr.ty, line));
            }
            ExprKind::Index(base, index) => {
                let (whole, key) = self.list_and_position(expr);
                let at = key.word;
                if let Type::Dict(..) = base.ty {
                    let kind = self.kind(&base.ty);
                    let line_number = self.line(line);
                    let address = self.call_runtime("rt_dict_at", &[whole.word, at, kind, line_number]).unwrap();
                    let found = self.part(whole, &base.ty, address, 0, &expr.ty, line);
                    self.release(key, &index.ty);
                    return Some(found);
                }
                if base.ty == Type::Str {
                    let line = self.line(line);
                    let letter = self.call_runtime("rt_str_at", &[whole.word, at, line]).unwrap();
                    self.release(whole, &base.ty);
                    letter
                } else {
                    let sure = expr.proof.fits;
                    let address = if sure { self.address_at(whole.word, at) } else { self.item_address(whole.word, at, line) };
                    return Some(self.part(whole, &base.ty, address, 0, &expr.ty, line));
                }
            }
            ExprKind::Best { list, field, by } => {
                let whole = self.look(list);
                let line_number = self.line(line);
                let at = if *by == Best::Random {
                    self.call_runtime("rt_list_pick", &[whole.word, line_number]).unwrap()
                } else {
                    let kind = self.kind(&expr.ty);
                    let field = self.field_number(*field);
                    let max = self.number(usize::from(*by == Best::Largest));
                    self.call_runtime("rt_list_best", &[whole.word, kind, field, max, line_number]).unwrap()
                };
                let address = self.address_at(whole.word, at);
                return Some(self.part(whole, &list.ty, address, 0, &expr.ty, line));
            }
            ExprKind::Len(list) => {
                let val = self.look(list);
                let len = self.list_part(val.word, LIST_LEN);
                self.release(val, &list.ty);
                len
            }
            ExprKind::Pick { max, a, b } => {
                let a = self.look(a).word;
                let b = self.look(b).word;
                // The first one wins a tie.
                let second = match (expr.ty == Type::Float, max) {
                    (true, true) => self.builder.ins().fcmp(FloatCC::GreaterThan, b, a),
                    (true, false) => self.builder.ins().fcmp(FloatCC::LessThan, b, a),
                    (false, true) => self.builder.ins().icmp(IntCC::SignedGreaterThan, b, a),
                    (false, false) => self.builder.ins().icmp(IntCC::SignedLessThan, b, a),
                };
                self.builder.ins().select(second, b, a)
            }
            ExprKind::Sort(list, field) => {
                let word = self.own(list);
                let Type::List(of) = &list.ty else { unreachable!("only lists are sorted") };
                let kind = self.kind(of);
                let field = self.field_number(*field);
                self.call_runtime("rt_list_sort", &[word, kind, field]);
                word
            }
            ExprKind::Rearrange(list, how) => {
                let word = self.own(list);
                self.call_runtime(how, &[word]);
                word
            }
            ExprKind::Pop(list, at) => {
                let at = at.as_ref().map(|at| (self.look(at), &at.ty));
                let whole = self.look(list).word;
                let line = self.line(line);
                let word = match (at, &list.ty) {
                    (Some((key, key_ty)), Type::Dict(..)) => {
                        let kind = self.kind(&list.ty);
                        let word = self.call_runtime("rt_dict_pop", &[whole, key.word, kind, line]).unwrap();
                        self.release(key, key_ty);
                        word
                    }
                    (Some((at, _)), _) => self.call_runtime("rt_list_take", &[whole, at.word, line]).unwrap(),
                    (None, _) => self.call_runtime("rt_list_pop", &[whole, line]).unwrap(),
                };
                if expr.ty.on_heap() && self.further_out(list.root()).is_some() {
                    let kind = self.kind(&expr.ty);
                    return Some(Val { word: self.call_runtime("rt_adopt", &[word, kind]).unwrap(), owned });
                }
                self.from_word(word, &expr.ty)
            }
            ExprKind::Ask { talk, question, agent } => {
                let asked = self.look(question);
                let agent = self.look(agent).word;
                // A conversation is a group with all its messages in one text,
                // and the number of tokens it has used.
                let talk_word = self.look(talk).word;
                let before = self.load(talk_word, 0, &Type::Str);
                let room = self.builder.create_sized_stack_slot(StackSlotData::new(StackSlotKind::ExplicitSlot, 8, 3));
                let after = self.builder.ins().stack_addr(I, room, 0);
                let line = self.line(line);
                // Added to as replies come in, also when the question fails.
                let used = self.builder.ins().iadd_imm_s(talk_word, 8);
                let said = self.call_runtime("rt_agent_go_on", &[agent, asked.word, before, after, used, line]).unwrap();
                self.release(asked, &question.ty);
                let messages = self.builder.ins().load(types::I64, TRUSTED, after, 0);
                self.keep(talk.root(), messages, &Type::Str);
                self.replace(messages, &Type::Str, talk_word);
                said
            }
            ExprKind::Dict(items) => {
                let exprs: Vec<&Expr> = items.iter().collect();
                let vals = self.several(&exprs, |_| true);
                let room = self.number(items.len() / 2);
                let dict = self.call_runtime("rt_dict_new", &[room]).unwrap();
                for (item, val) in items.chunks(2).zip(vals.chunks(2)) {
                    let address = self.dict_place(dict, val[0], &expr.ty);
                    self.replace(val[1].word, &item[1].ty, address);
                }
                dict
            }
            ExprKind::Get(dict, key, other) => {
                let exprs: [&Expr; 3] = [dict, key, other];
                let vals = self.several(&exprs, |i| i == 2);
                let kind = self.kind(&dict.ty);
                let other = self.to_word(vals[2].word, &other.ty);
                if expr.ty.on_heap() && !self.repeated {
                    self.shared.copies.push((line, expr.ty.a()));
                }
                let word = self.call_runtime("rt_dict_get", &[vals[0].word, vals[1].word, kind, other]).unwrap();
                self.done(&exprs[..2], &vals[..2]);
                self.from_word(word, &expr.ty)
            }
            ExprKind::Choose(cond, a, b) => {
                let cond = self.test(cond);
                let yes = self.builder.create_block();
                let no = self.builder.create_block();
                let after = self.builder.create_block();
                let result = self.builder.append_block_param(after, machine_type(&expr.ty));
                self.builder.ins().brif(cond, yes, &[], no, &[]);
                for (block, side) in [(yes, a), (no, b)] {
                    self.builder.switch_to_block(block);
                    let word = self.own(side);
                    self.builder.ins().jump(after, &[word.into()]);
                }
                self.builder.switch_to_block(after);
                result
            }
            ExprKind::Mixed(parts) => self.mixed(parts),
            ExprKind::Kind(ty) => self.kind(ty),
            ExprKind::In(item, list) => {
                let exprs: [&Expr; 2] = [item, list];
                let vals = self.several(&exprs, |_| false);
                let word = self.to_word(vals[0].word, &item.ty);
                let kind = self.kind(&item.ty);
                let found = self.call_runtime("rt_list_contains", &[vals[1].word, word, kind]).unwrap();
                self.done(&exprs, &vals);
                found
            }
            ExprKind::Agent(index, answer) => {
                let id = self.shared.agent(*index, answer.as_ref());
                self.data(id)
            }
            ExprKind::Runtime(name, args, with_line) => {
                let exprs: Vec<&Expr> = args.iter().collect();
                let vals = self.several(&exprs, |_| false);
                let inputs = RUNTIME.iter().find(|(n, ..)| n == name).unwrap().1;
                let mut words = Vec::new();
                for ((expr, val), input) in exprs.iter().zip(&vals).zip(inputs) {
                    // Where any kind of value can be given, it is given as one word.
                    words.push(if *input == I { self.to_word(val.word, &expr.ty) } else { val.word });
                }
                if *with_line {
                    words.push(self.line(line));
                }
                let result = self.call_runtime(name, &words);
                self.done(&exprs, &vals);
                result?
            }
        };
        Some(Val { word, owned })
    }

    /// f"...", made in one text from start to end.
    fn mixed(&mut self, parts: &[(Expr, Look)]) -> Value {
        let exprs: Vec<&Expr> = parts.iter().map(|(expr, _)| expr).collect();
        let vals = self.several(&exprs, |_| false);
        let written: usize = parts.iter().map(|(e, _)| if let ExprKind::Str(text) = &e.kind { text.len() } else { 12 }).sum();
        let room = self.number(written);
        let mut at = self.call_runtime("rt_mix_new", &[room]).unwrap();
        for ((part, look), val) in parts.iter().zip(&vals) {
            let plain = *look == Look::default();
            if let ExprKind::Str(more) = &part.kind {
                if plain && (1..=16).contains(&more.len()) {
                    at = self.add_short(at, more);
                    continue;
                }
            }
            let look = self.builder.ins().iconst(I, packed(look));
            at = match &part.ty {
                Type::Str if plain => {
                    let used_up = self.builder.ins().iconst(B, 1);
                    self.call_runtime("rt_str_join", &[at, val.word, used_up])
                }
                Type::Int => self.call_runtime("rt_mix_int", &[at, val.word, look]),
                Type::Float => self.call_runtime("rt_mix_float", &[at, val.word, look]),
                Type::Bool => self.call_runtime("rt_mix_bool", &[at, val.word, look]),
                Type::Str => self.call_runtime("rt_mix_str", &[at, val.word, look]),
                ty => {
                    let kind = self.kind(ty);
                    self.call_runtime("rt_mix_value", &[at, val.word, kind, look])
                }
            }
            .unwrap();
        }
        self.done(&exprs, &vals);
        at
    }

    /// Put a short text that is written in the program at the end of another
    /// one, here if there is room, or else with the runtime's help.
    fn add_short(&mut self, to: Value, more: &str) -> Value {
        // Must match `Str` in runtime/values.rs.
        const LEN: i32 = 0;
        const ROOM: i32 = 8;
        const BYTES: i32 = 16;
        let quick = self.builder.create_block();
        let slow = self.builder.create_block();
        let after = self.builder.create_block();
        let result = self.builder.append_block_param(after, types::I64);
        self.builder.set_cold_block(slow);
        let flags = self.memory(TEXT);
        let len = self.builder.ins().load(types::I64, flags, to, LEN);
        let room = self.builder.ins().load(types::I64, flags, to, ROOM);
        let need = self.builder.ins().iadd_imm_s(len, more.len() as i64);
        // Text that is part of the program has no room at all, so it never fits.
        let fits = self.builder.ins().icmp(IntCC::UnsignedLessThanOrEqual, need, room);
        self.builder.ins().brif(fits, quick, &[], slow, &[]);
        self.builder.switch_to_block(quick);
        let end = self.builder.ins().iadd(to, len);
        // Not lined up on a multiple of its size, unlike everything else.
        let anywhere = flags.with_aligned(false);
        let mut rest = more.as_bytes();
        let mut offset = BYTES;
        while !rest.is_empty() {
            let (size, ty) = match rest.len() {
                8.. => (8, types::I64),
                4.. => (4, types::I32),
                2.. => (2, types::I16),
                _ => (1, types::I8),
            };
            let mut number = [0; 8];
            number[..size].copy_from_slice(&rest[..size]);
            let piece = self.builder.ins().iconst(ty, i64::from_le_bytes(number));
            self.builder.ins().store(anywhere, piece, end, offset);
            rest = &rest[size..];
            offset += size as i32;
        }
        self.builder.ins().store(flags, need, to, LEN);
        self.builder.ins().jump(after, &[to.into()]);
        self.builder.switch_to_block(slow);
        let id = self.shared.text(more);
        let more = self.data(id);
        let used_up = self.builder.ins().iconst(types::I8, 1);
        let joined = self.call_runtime("rt_str_join", &[to, more, used_up]).unwrap();
        self.builder.ins().jump(after, &[joined.into()]);
        self.builder.switch_to_block(after);
        result
    }

    /// The field to compare by, or -1 for the whole item.
    fn field_number(&mut self, field: Option<usize>) -> Value {
        self.builder.ins().iconst(types::I64, field.map_or(-1, |f| f as i64))
    }

    fn float_op(&mut self, op: BinOp, a: Value, b: Value, line: usize) -> Value {
        if matches!(op, BinOp::Div | BinOp::FloorDiv | BinOp::Mod) {
            let zero = self.builder.ins().f64const(0.0);
            let bad = self.builder.ins().fcmp(FloatCC::Equal, b, zero);
            self.check(bad, "rt_fail_divide", line);
        }
        match op {
            BinOp::Add => self.builder.ins().fadd(a, b),
            BinOp::Sub => self.builder.ins().fsub(a, b),
            BinOp::Mul => self.builder.ins().fmul(a, b),
            BinOp::Div => self.builder.ins().fdiv(a, b),
            BinOp::FloorDiv => self.call_runtime("rt_float_floor_div", &[a, b]).unwrap(),
            BinOp::Mod => self.call_runtime("rt_float_mod", &[a, b]).unwrap(),
            BinOp::Eq => self.builder.ins().fcmp(FloatCC::Equal, a, b),
            BinOp::Ne => self.builder.ins().fcmp(FloatCC::NotEqual, a, b),
            BinOp::Lt => self.builder.ins().fcmp(FloatCC::LessThan, a, b),
            BinOp::Le => self.builder.ins().fcmp(FloatCC::LessThanOrEqual, a, b),
            BinOp::Gt => self.builder.ins().fcmp(FloatCC::GreaterThan, a, b),
            BinOp::Ge => self.builder.ins().fcmp(FloatCC::GreaterThanOrEqual, a, b),
            _ => unreachable!("bits are only for ints"),
        }
    }

    /// The machine rounds toward zero; Python rounds down.
    fn round_down(&mut self, b: Value, quotient: Option<Value>, rest: Value) -> Value {
        let has_rest = self.builder.ins().icmp_imm_s(IntCC::NotEqual, rest, 0);
        let signs = self.builder.ins().bxor(rest, b);
        let differ = self.builder.ins().icmp_imm_s(IntCC::SignedLessThan, signs, 0);
        let adjust = self.builder.ins().band(has_rest, differ);
        match quotient {
            Some(quotient) => {
                let lower = self.builder.ins().iadd_imm_s(quotient, -1);
                self.builder.ins().select(adjust, lower, quotient)
            }
            None => {
                let shifted = self.builder.ins().iadd(rest, b);
                self.builder.ins().select(adjust, shifted, rest)
            }
        }
    }

    /// Whole-number work that opt.rs proved can't go wrong: the result fits, or
    /// the divisor is above 0. `not_negative` says that both sides are 0 or more.
    fn sure_op(&mut self, op: BinOp, a: Value, b: Value, not_negative: bool) -> Value {
        match (op, not_negative) {
            (BinOp::Add, _) => self.builder.ins().iadd(a, b),
            (BinOp::Sub, _) => self.builder.ins().isub(a, b),
            (BinOp::Mul, _) => self.builder.ins().imul(a, b),
            (BinOp::Mod, true) => self.builder.ins().urem(a, b),
            (BinOp::FloorDiv, true) => self.builder.ins().udiv(a, b),
            (BinOp::Mod, false) => {
                let rest = self.builder.ins().srem(a, b);
                let shifted = self.builder.ins().iadd(rest, b);
                let below = self.builder.ins().icmp_imm_s(IntCC::SignedLessThan, rest, 0);
                self.builder.ins().select(below, shifted, rest)
            }
            _ => {
                let quotient = self.builder.ins().sdiv(a, b);
                let back = self.builder.ins().imul(quotient, b);
                let rest = self.builder.ins().isub(a, back);
                let below = self.builder.ins().icmp_imm_s(IntCC::SignedLessThan, rest, 0);
                let lower = self.builder.ins().iadd_imm_s(quotient, -1);
                self.builder.ins().select(below, lower, quotient)
            }
        }
    }

    /// The machine only looks at the lowest 6 bits of `by`.
    fn shift(&mut self, left: bool, a: Value, by: Value, line: usize) -> Value {
        let negative = self.builder.ins().icmp_imm_s(IntCC::SignedLessThan, by, 0);
        self.check(negative, "rt_fail_shift", line);
        let most = self.number(63);
        let near = self.builder.ins().umin(by, most);
        if !left {
            return self.builder.ins().sshr(a, near);
        }
        let result = self.builder.ins().ishl(a, near);
        let back = self.builder.ins().sshr(result, near);
        let lost = self.builder.ins().icmp(IntCC::NotEqual, back, a);
        let far = self.builder.ins().icmp_imm_s(IntCC::SignedGreaterThan, by, 63);
        let any = self.builder.ins().icmp_imm_s(IntCC::NotEqual, a, 0);
        let gone = self.builder.ins().band(far, any);
        let over = self.builder.ins().bor(lost, gone);
        self.check(over, "rt_fail_overflow", line);
        result
    }

    /// Works on ints and on bools (for "==" and "!=").
    fn int_op(&mut self, op: BinOp, a: Value, b: Value, line: usize) -> Value {
        let compare = |cc| Some(cc);
        let cc = match op {
            BinOp::Eq => compare(IntCC::Equal),
            BinOp::Ne => compare(IntCC::NotEqual),
            BinOp::Lt => compare(IntCC::SignedLessThan),
            BinOp::Le => compare(IntCC::SignedLessThanOrEqual),
            BinOp::Gt => compare(IntCC::SignedGreaterThan),
            BinOp::Ge => compare(IntCC::SignedGreaterThanOrEqual),
            _ => None,
        };
        if let Some(cc) = cc {
            return self.builder.ins().icmp(cc, a, b);
        }
        match op {
            BinOp::Add | BinOp::Sub | BinOp::Mul => {
                let (result, over) = match op {
                    BinOp::Add => self.builder.ins().sadd_overflow(a, b),
                    BinOp::Sub => self.builder.ins().ssub_overflow(a, b),
                    _ => self.builder.ins().smul_overflow(a, b),
                };
                self.check(over, "rt_fail_overflow", line);
                result
            }
            BinOp::FloorDiv | BinOp::Mod => {
                let by_zero = self.builder.ins().icmp_imm_s(IntCC::Equal, b, 0);
                self.check(by_zero, "rt_fail_divide", line);
                if op == BinOp::Mod {
                    let rest = self.builder.ins().srem(a, b);
                    return self.round_down(b, None, rest);
                }
                // The one division whose answer does not fit: MIN // -1.
                let is_min = self.builder.ins().icmp_imm_s(IntCC::Equal, a, i64::MIN);
                let by_minus_one = self.builder.ins().icmp_imm_s(IntCC::Equal, b, -1);
                let too_big = self.builder.ins().band(is_min, by_minus_one);
                self.check(too_big, "rt_fail_overflow", line);
                let quotient = self.builder.ins().sdiv(a, b);
                // Dividing is slow, so work out the rest without doing it again.
                let back = self.builder.ins().imul(quotient, b);
                let rest = self.builder.ins().isub(a, back);
                self.round_down(b, Some(quotient), rest)
            }
            BinOp::BitAnd => self.builder.ins().band(a, b),
            BinOp::BitOr => self.builder.ins().bor(a, b),
            BinOp::BitXor => self.builder.ins().bxor(a, b),
            BinOp::Left | BinOp::Right => self.shift(op == BinOp::Left, a, b, line),
            _ => unreachable!("\"/\" always works on floats"),
        }
    }
}

/// How to show a value, in one number. Must match `Look` in runtime/mix.rs.
fn packed(look: &Look) -> i64 {
    let side = match look.side {
        None => 0,
        Some('<') => 1,
        Some('>') => 2,
        _ => 3,
    };
    let flags = i64::from(look.zeros) | i64::from(look.commas) << 1 | i64::from(look.percent) << 2;
    look.width as i64 | side << 10 | flags << 12 | look.decimals.map_or(0, |d| d as i64 + 1) << 15
}
