//! Which of the program's pages look at files or change them. Those that
//! change something run on their own, so that nobody has to think about two
//! visitors at once. The runtime sees to that; here it is found out.

use crate::typed::{ExprKind, Program, StmtKind, each_stmt};

/// 0 if a function never touches files, 1 if it only looks, 2 if it changes them.
pub fn touches(program: &Program, func: usize) -> u8 {
    let (mut seen, mut next, mut most) = (vec![false; program.funcs.len()], vec![func], 0);
    while let Some(index) = next.pop() {
        if std::mem::replace(&mut seen[index], true) {
            continue;
        }
        each_stmt(&program.funcs[index].body, &mut |stmt| {
            if let StmtKind::Parallel(p) = &stmt.kind {
                next.extend(p.jobs.iter().map(|job| job.func));
            }
            for e in stmt.exprs() {
                e.visit(&mut |e| match &e.kind {
                    ExprKind::Call(other, _) => next.push(*other),
                    ExprKind::Agent(agent, _) => next.extend(program.agents[*agent].tools.iter().map(|tool| program.tools[*tool].run)),
                    ExprKind::Runtime(name, ..) => most = most.max(touch(name)),
                    _ => {}
                });
            }
        });
    }
    most
}

fn touch(runtime: &str) -> u8 {
    match runtime {
        "rt_file_read" | "rt_file_exists" | "rt_file_list" | "rt_file_real" | "rt_web_file" | "rt_sqlite_query" => 1,
        "rt_file_write" | "rt_file_replace" | "rt_file_append" | "rt_file_delete" | "rt_file_make_folder" | "rt_run" | "rt_sqlite_run" | "rt_sqlite_together" => 2,
        _ => 0,
    }
}
