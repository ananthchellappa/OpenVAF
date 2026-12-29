use hir::{
    ArrayAssignmentRhs, AssignmentLhs, BranchWrite, Case, CaseCond, ContributeKind, Event, ExprId,
    GlobalEvent, MonitoredEvent, NamedEvent, Node, Stmt, StmtId, Type,
};
use mir::builder::InstBuilder;
use mir::{Block, Opcode, Value, FALSE, F_ONE, F_ZERO, ONE, TRUE, ZERO};

use crate::body::BodyLoweringCtx;
use crate::ctx::{LoopTargets, SetupStmt};
use crate::{CallBackKind, CurrentKind, EventKind, EventSite, LoweringCtx, ParamKind, PlaceKind};

impl BodyLoweringCtx<'_, '_, '_> {
    pub(super) fn lower_stmt(&mut self, stmnt: StmtId) {
        let id = stmnt;
        // TODO(msrv): let .. else
        let stmnt = if let Some(stmnt) = self.body.get_stmt(stmnt) {
            stmnt
        } else {
            return;
        };
        // behind a call that stands too deep nothing is lowered (`LoweringCtx::call_too_deep`)
        if self.ctx.call_too_deep.is_some() {
            return;
        }
        // one level deeper, until this returns (`LoweringCtx::depth`)
        self.ctx.depth += 1;
        match stmnt {
            Stmt::Expr(expr) => {
                self.lower_expr(expr);
            }
            // a candidate is a statement of the analog block: none while the body of an
            // analog function is lowered, which has statements with numbers of its own
            Stmt::EventControl { events: [Event::Global { .. }], body }
                if !self.ctx.compact
                    && self.ctx.returns.is_empty()
                    && self.ctx.setup_stmt.is_none()
                    && self.ctx.setup_candidates.contains(&id)
                    && !self.ctx.setup_statements.at_event.contains(&id) =>
            {
                self.lower_setup_statement(id, body)
            }
            Stmt::EventControl { events: [Event::Global { kind, phases }], body }
                if !self.ctx.compact =>
            {
                self.lower_global_event(*kind, phases, body)
            }
            Stmt::EventControl { events, body } => self.lower_event_control(events, body),
            // The statement only reports that the event was raised. Whether and when
            // the event occurs, and so the statements that wait for it run, is
            // decided by the simulator.
            Stmt::EventTrigger { event } => {
                self.ctx.def_place(PlaceKind::EventRaised(event), F_ONE)
            }
            // "variable_identifier [ analog_expression ] = analog_expression" (Verilog-AMS
            // 2023, Syntax 5-7) with an index that is not constant: the index and the value
            // are computed, then the element that the index selects changes
            Stmt::Assignment { lhs: AssignmentLhs::ArraySelect(dst), rhs } => {
                let select = self.body.array_select(dst).unwrap();
                let index = self.lower_array_index(&select);
                let val_ = self.lower_expr(rhs);
                self.ctx.write_array_element(index, &select.var_elements(), val_);
            }
            Stmt::Assignment { lhs, rhs } => {
                let val_ = self.lower_expr(rhs);
                self.ctx.def_place(lhs.into(), val_);
            }
            // "array_analog_variable_lvalue = array_analog_variable_rvalue" (Verilog-AMS 2023,
            // Syntax 5-7): an assignment pattern or another array. Every value is computed,
            // then the elements change: `x = '{x[1], x[0]};` exchanges the two.
            Stmt::ArrayAssignment(assign) => {
                let vals: Vec<Value> = match assign.rhs() {
                    // a list that stands several times ('{n{a, b}}): each value is
                    // computed once ("the operands shall be evaluated exactly once", 4.2.13)
                    ArrayAssignmentRhs::Pattern { vals, places } => {
                        let vals: Vec<Value> =
                            vals.iter().map(|&val| self.lower_expr(val)).collect();
                        places.iter().map(|&at| vals[at as usize]).collect()
                    }
                    ArrayAssignmentRhs::Vars(vars) => {
                        vars.into_iter().map(|var| self.ctx.read_variable(var)).collect()
                    }
                    ArrayAssignmentRhs::Params(params) => {
                        params.into_iter().map(|param| self.ctx.read_parameter(param)).collect()
                    }
                };
                for (dst, val) in assign.dst().zip(vals) {
                    self.ctx.def_place(PlaceKind::Var(dst), val);
                }
            }
            Stmt::Contribute { kind, branch, rhs } => {
                self.contribute(kind == ContributeKind::Potential, branch, rhs)
            }
            Stmt::IndirectContribute { kind, branch, constraint_lhs, constraint_rhs } => self
                .indirect_contribute(
                    kind == ContributeKind::Potential,
                    branch,
                    constraint_lhs,
                    constraint_rhs,
                ),

            Stmt::Block { body } => {
                for stmt in body {
                    self.lower_stmt(*stmt)
                }
            }
            Stmt::If { cond, then_branch, else_branch } => {
                let cond_ = self.lower_expr(cond);

                self.ctx.make_cond(cond_, |ctx, branch| {
                    let stmt = if branch { then_branch } else { else_branch };
                    BodyLoweringCtx { body: self.body, path: self.path, ctx }.lower_stmt(stmt);
                });
            }
            Stmt::ForLoop { init, cond, incr, body } => {
                self.lower_stmt(init);
                self.lower_loop(cond, body, Some(incr));
            }
            Stmt::WhileLoop { cond, body } => self.lower_loop(cond, body, None),
            Stmt::RepeatLoop { count, body } => self.lower_repeat(count, body),
            Stmt::Break => {
                let target = self.ctx.loops.last().expect("a break stands in a loop").break_to;
                self.lower_jump(target)
            }
            Stmt::Continue => {
                let target = match self.ctx.loops.last().expect("a continue stands in a loop") {
                    LoopTargets { continue_to: Some(target), .. } => *target,
                    LoopTargets { continue_to: None, .. } => {
                        let target = self.ctx.create_block();
                        self.ctx.loops.last_mut().unwrap().continue_to = Some(target);
                        target
                    }
                };
                self.lower_jump(target)
            }
            Stmt::Return => {
                let exit = match *self.ctx.returns.last().expect("a return stands in a function") {
                    Some(exit) => exit,
                    None => {
                        let exit = self.ctx.create_block();
                        *self.ctx.returns.last_mut().unwrap() = Some(exit);
                        exit
                    }
                };
                self.lower_jump(exit)
            }
            Stmt::Case { discr, case_arms } => self.lower_case(discr, case_arms),
        }
        self.ctx.depth -= 1;
    }

    /// `@(initial_step(phases))` and `@(final_step(phases))` run their body only
    /// if the simulator sets the INITIAL_STEP / FINAL_STEP flag and (when phases
    /// are given) one of the phases is the current analysis.
    fn lower_global_event(&mut self, kind: GlobalEvent, phases: &[String], body: StmtId) {
        // in a statement of the set-up: that one computes in every evaluation
        if let Some(stmt) = &mut self.ctx.setup_stmt {
            stmt.refused = true;
        }
        let flag = match kind {
            GlobalEvent::InitialStep => ParamKind::InitialStep,
            GlobalEvent::FinalStep => ParamKind::FinalStep,
        };
        let flag = self.ctx.use_param(flag);
        self.ctx.make_cond(flag, |ctx, is_set| {
            if !is_set {
                return;
            }
            if phases.is_empty() {
                BodyLoweringCtx { body: self.body, path: self.path, ctx }.lower_stmt(body);
                return;
            }
            let in_phase = Self::any_analysis(ctx, phases);
            ctx.make_cond(in_phase, |ctx, in_phase| {
                if in_phase {
                    BodyLoweringCtx { body: self.body, path: self.path, ctx }.lower_stmt(body);
                }
            });
        });
    }

    /// `@(initial_step) body` at the top of the analog block as a statement of the set-up,
    /// see [`SetupStatements`](crate::SetupStatements).
    ///
    /// The body is lowered for its values, which are computed in every evaluation: without
    /// its system tasks. A variable that the plan names has, behind the statement, the
    /// value that this computed.
    ///
    /// Then the body is lowered once more under the flag of the event, from the values
    /// that the variables had in front of the statement and with its system tasks: that is
    /// the statement at its event, as it was lowered before. Every other variable that the
    /// body assigned has, behind the statement, the value of this one at the event and the
    /// value from in front of the statement otherwise, as before. For a variable that the
    /// plan names it computes what the first one computed, and nothing reads it: so no
    /// value of the first one depends on the flag. It is left out where the body has no
    /// system task and assigns no other variable.
    ///
    /// One lowering with each system task under the flag where it stands would be smaller,
    /// and would lose what this is for: a branch on the flag in the body makes every value
    /// that is joined behind it one that depends on the flag, for the analysis of what the
    /// set-up knows (it marks the phis in the dominance frontier of a branch). In
    /// `if (p < 0) begin $strobe("..."); x = 1; end else x = 2;` the set-up would not know
    /// `x` (the cases of `setup_statements` in `sim_back`; the statement of the BSIM4 has
    /// more than 200 system tasks, most of them under conditions).
    ///
    /// Where `sim_back` asks which variables the plan is to name
    /// ([`SetupStatements::asking`](crate::SetupStatements::asking)), the body is lowered
    /// for its values alone, and each variable that it assigned is behind the statement a
    /// value of its own, with one place for that value and one for the value in front.
    fn lower_setup_statement(&mut self, stmt: StmtId, body: StmtId) {
        let flag = self.ctx.use_param(ParamKind::InitialStep);
        // the values in front of the statement are those at the end of this block, which
        // is complete once the body begins in a block of its own
        let front = self.ctx.current_block();
        let first = self.ctx.create_block();
        self.ctx.ins().jump(first);
        self.ctx.switch_to_block(first);
        self.ctx.seal_block(first);

        let values_only = true;
        self.ctx.setup_stmt =
            Some(SetupStmt { values_only, written: Vec::new(), tasks: 0, refused: false });
        self.lower_stmt(body);
        let SetupStmt { written, tasks, refused, .. } = self.ctx.setup_stmt.take().unwrap();
        self.ctx.intern.setup_stmts.push(stmt);

        // the variables: the place, the variable, the value of the body, the value in front
        let written: Vec<(mir_build::Place, hir::Variable, Value, Value)> = written
            .into_iter()
            .map(|place| {
                let PlaceKind::Var(var) = self.ctx.places[place] else {
                    unreachable!("a statement of the set-up assigns variables")
                };
                let value = self.ctx.func.use_var(place);
                let in_front = self.ctx.func.use_var_at(place, front);
                (place, var, value, in_front)
            })
            .collect();
        for &(_, var, ..) in &written {
            self.ctx.intern.setup_stmt_vars.push((stmt, var));
        }

        if self.ctx.setup_statements.asking {
            for (place, var, value, in_front) in written {
                let behind = self.ctx.ins().optbarrier(value);
                self.ctx.func.def_var(place, behind);
                self.ctx.def_place(PlaceKind::InitialStepValue(var), behind);
                self.ctx.def_place(PlaceKind::InitialStepEntry(var), in_front);
            }
            if refused {
                self.ctx.intern.setup_stmts_refused.push(stmt);
            }
            return;
        }
        // a statement that was refused when the plan was asked for stays at its event
        debug_assert!(!refused);

        let in_every_evaluation =
            |ctx: &LoweringCtx, var: hir::Variable| ctx.setup_statements.vars.contains(&var);
        let at_event_only = written.iter().any(|&(_, var, ..)| !in_every_evaluation(self.ctx, var));
        if tasks != 0 || at_event_only {
            self.ctx.make_cond(flag, |ctx, is_set| {
                if is_set {
                    for &(place, _, _, in_front) in &written {
                        ctx.func.def_var(place, in_front);
                    }
                    let values_only = false;
                    ctx.setup_stmt = Some(SetupStmt {
                        values_only,
                        written: Vec::new(),
                        tasks: 0,
                        refused: false,
                    });
                    BodyLoweringCtx { body: self.body, path: self.path, ctx }.lower_stmt(body);
                    ctx.setup_stmt = None;
                } else {
                    for &(place, var, _, in_front) in &written {
                        if !in_every_evaluation(ctx, var) {
                            ctx.func.def_var(place, in_front);
                        }
                    }
                }
            });
        }
        // what the body computed in every evaluation: also behind the body at its event,
        // which computed the same
        for (place, var, value, _) in written {
            if in_every_evaluation(self.ctx, var) {
                self.ctx.func.def_var(place, value);
            }
        }
    }

    /// `@(event or event ...) body` runs its body if one of the events is active.
    ///
    /// A monitored event (the call of an event function) and a named event are active
    /// if the simulator set their trigger: the compiler only describes the event, see
    /// [`lower_monitored_event`](Self::lower_monitored_event) and
    /// [`lower_named_event`](Self::lower_named_event). Global events are active as in
    /// [`lower_global_event`](Self::lower_global_event), with compact-model Verilog-A
    /// they are always active.
    fn lower_event_control(&mut self, events: &[Event], body: StmtId) {
        // in a statement of the set-up: that one computes in every evaluation
        if let Some(stmt) = &mut self.ctx.setup_stmt {
            stmt.refused = true;
        }
        let mut always = false;
        let mut active: Option<Value> = None;
        for event in events {
            let is_active = match event {
                Event::Global { .. } if self.ctx.compact => {
                    always = true;
                    continue;
                }
                Event::Global { kind, phases } => {
                    let flag = match kind {
                        GlobalEvent::InitialStep => ParamKind::InitialStep,
                        GlobalEvent::FinalStep => ParamKind::FinalStep,
                    };
                    let flag = self.ctx.use_param(flag);
                    if phases.is_empty() {
                        flag
                    } else {
                        self.ctx.make_select(flag, |ctx, is_set| {
                            if is_set {
                                Self::any_analysis(ctx, phases)
                            } else {
                                FALSE
                            }
                        })
                    }
                }
                // described even if another event of the list is always active
                Event::Monitored { kind, args, .. } => self.lower_monitored_event(*kind, args),
                Event::Named { name } => self.lower_named_event(self.body.into_named_event(*name)),
                // an error was reported
                _ => continue,
            };
            active = Some(match active {
                Some(active) => {
                    self.ctx.make_select(
                        active,
                        |_, is_active_| {
                            if is_active_ {
                                TRUE
                            } else {
                                is_active
                            }
                        },
                    )
                }
                None => is_active,
            });
        }
        if always {
            self.lower_stmt(body);
        } else if let Some(active) = active {
            self.ctx.make_cond(active, |ctx, is_active| {
                if is_active {
                    BodyLoweringCtx { body: self.body, path: self.path, ctx }.lower_stmt(body);
                }
            });
        }
    }

    /// Describes the monitored event `kind(args)` for the simulator and returns
    /// whether it occurs in this evaluation.
    ///
    /// Eval stores every argument of the event function as a real (0 if it is not
    /// given) and reads the trigger, which only the simulator writes. A null argument
    /// (`None`) is an argument that is not given. The compiled module neither detects
    /// the event nor controls the time step.
    fn lower_monitored_event(&mut self, kind: MonitoredEvent, args: &[Option<ExprId>]) -> Value {
        let site = self.ctx.intern.events.len() as u32;
        let mut args_given = 0;
        for arg in 0..kind.num_args() {
            let val = match args.get(arg) {
                Some(&Some(expr)) => {
                    args_given |= 1 << arg;
                    self.lower_expr(expr)
                }
                _ => F_ZERO,
            };
            self.ctx.def_place(PlaceKind::EventArg(site, arg as u32), val);
        }
        let kind = EventKind::Monitored(kind);
        self.ctx.intern.events.push(EventSite { kind, args_given, site });
        self.event_reached(site);
        let trigger = self.ctx.use_param(ParamKind::EventTrigger(site));
        self.ctx.ins().ine(trigger, ZERO)
    }

    /// Marks that an event control that waits for the event `site` stands here, see
    /// [`PlaceKind::EventReached`].
    fn event_reached(&mut self, site: u32) {
        let wait = self.ctx.num_event_waits;
        self.ctx.num_event_waits += 1;
        self.ctx.def_place(PlaceKind::EventReached { site, wait }, TRUE);
    }

    /// Describes the named event `event` for the simulator and returns whether it
    /// occurs in this evaluation.
    ///
    /// A named event that is waited for has one entry in the events table, where its
    /// first `@` that can be reached stands. All statements that wait for it read the
    /// trigger of that entry, which only the simulator writes. Its argument is
    /// `raised`, which eval stores in every evaluation: 1 if a statement that triggers
    /// the event ran, 0 otherwise. The compiled module does not decide when a named
    /// event occurs.
    fn lower_named_event(&mut self, event: NamedEvent) -> Value {
        let kind = EventKind::Named(event);
        let events = &mut self.ctx.intern.events;
        let site = match events.iter().position(|site| site.kind == kind) {
            Some(site) => site as u32,
            None => {
                let site = events.len() as u32;
                events.push(EventSite { kind, args_given: 1, site });
                site
            }
        };
        self.event_reached(site);
        // stored also if no statement triggers the event
        self.ctx.dec_place(PlaceKind::EventRaised(event));
        let trigger = self.ctx.use_param(ParamKind::EventTrigger(site));
        self.ctx.ins().ine(trigger, ZERO)
    }

    /// `analysis(phases[0]) || analysis(phases[1]) || ...`
    fn any_analysis(ctx: &mut LoweringCtx, phases: &[String]) -> Value {
        let (phase, rest) = phases.split_first().unwrap();
        let name = ctx.sconst(phase);
        let is_phase = ctx.call1(CallBackKind::Analysis, &[name]);
        let is_phase = ctx.insert_cast(is_phase, &Type::Integer, &Type::Bool);
        if rest.is_empty() {
            return is_phase;
        }
        ctx.make_select(
            is_phase,
            |ctx, is_phase| if is_phase { TRUE } else { Self::any_analysis(ctx, rest) },
        )
    }

    /// Seals the blocks that it makes and no other. The block in which the case starts
    /// is the caller's: it is the head of a loop when the case stands in a function that
    /// is called in the condition of the loop, and has all its predecessors only behind
    /// the body of the loop.
    fn lower_case(&mut self, discr: ExprId, case_arms: &[Case]) {
        let discr_op = match self.body.expr_type(discr) {
            Type::Real => Opcode::Feq,
            Type::Integer => Opcode::Ieq,
            Type::Bool => Opcode::Beq,
            Type::String => Opcode::Seq,
            Type::Array { .. } => todo!(),
            ty => unreachable!("Invalid type {}", ty),
        };
        let discr = self.lower_expr(discr);
        let end = self.ctx.create_block();

        for Case { cond, body } in case_arms {
            // TODO does default mean that further cases are ignored?
            // standard seems to suggest that no matter where the default case is placed that all
            // other conditions are tested prior
            let vals = match cond {
                CaseCond::Vals(vals) => vals,
                CaseCond::Default => continue,
            };

            // Create the body block
            let body_head = self.ctx.create_block();

            for val in vals {
                // Lower the condition (val == discriminant)
                let val_ = self.lower_expr(*val);

                let old_loc = self.ctx.get_srcloc();
                self.ctx.set_srcloc(mir::SourceLoc::new(u32::from(*val) as i32 + 1));
                let cond = self.ctx.ins().binary1(discr_op, val_, discr);
                self.ctx.set_srcloc(old_loc);

                // Create the next block. Only this branch leads to it, so it is sealed
                // here: the default arm starts in the last one, and its statement may
                // leave it for blocks of its own (an if, a loop).
                let next_block = self.ctx.create_block();
                self.ctx.ins().branch(cond, body_head, next_block, false);
                self.ctx.seal_block(next_block);

                self.ctx.switch_to_block(next_block);
            }

            self.ctx.seal_block(body_head);

            // lower the body
            let next = self.ctx.current_block();
            self.ctx.switch_to_block(body_head);
            self.lower_stmt(*body);
            self.ctx.ins().jump(end);
            self.ctx.switch_to_block(next);
        }

        if let Some(default_case) =
            case_arms.iter().find(|arm| matches!(arm.cond, CaseCond::Default))
        {
            self.lower_stmt(default_case.body);
        }

        self.ctx.ins().jump(end);

        self.ctx.seal_block(end);
        self.ctx.switch_to_block(end);
    }

    /// A jump statement (Verilog-AMS 2023, 5.11): the block ends with the jump to `target`.
    /// What stands behind the statement is never reached. It is lowered into a block of
    /// its own that nothing leads to, and is gone with that block.
    fn lower_jump(&mut self, target: Block) {
        self.ctx.ins().jump(target);
        let behind = self.ctx.create_block();
        self.ctx.switch_to_block(behind);
        self.ctx.seal_block(behind);
    }

    /// `while (cond) body` and, with `incr`, the loop of `for (init; cond; incr) body`.
    ///
    /// `break` jumps to the block behind the loop, which has all its predecessors only
    /// when the body is lowered. `continue` "jumps to the end of the loop and executes the
    /// loop control if present" (5.11): to the condition of a `while` loop, and to the step
    /// of a `for` loop, which gets a block of its own if a `continue` jumps to it.
    fn lower_loop(&mut self, cond: ExprId, body: StmtId, incr: Option<StmtId>) {
        let loop_cond_head = self.ctx.create_block();
        let loop_body_head = self.ctx.create_block();
        let loop_end = self.ctx.create_block();

        self.ctx.ins().jump(loop_cond_head);
        self.ctx.switch_to_block(loop_cond_head);

        let cond = self.lower_expr(cond);
        self.ctx.ins().br_loop(cond, loop_body_head, loop_end);
        self.ctx.seal_block(loop_body_head);

        self.ctx.switch_to_block(loop_body_head);
        let continue_to = if incr.is_some() { None } else { Some(loop_cond_head) };
        self.ctx.loops.push(LoopTargets { break_to: loop_end, continue_to });
        self.lower_stmt(body);
        let targets = self.ctx.loops.pop().unwrap();
        if let Some(incr) = incr {
            if let Some(step) = targets.continue_to {
                self.ctx.ins().jump(step);
                self.ctx.switch_to_block(step);
                self.ctx.seal_block(step);
            }
            self.lower_stmt(incr);
        }
        self.ctx.ins().jump(loop_cond_head);

        self.ctx.seal_block(loop_cond_head);
        self.ctx.seal_block(loop_end);

        self.ctx.switch_to_block(loop_end);
    }

    /// `repeat (count) body` runs `body` `count` times. "The repeat and while expressions
    /// shall be evaluated once before the execution of any statement in order to determine
    /// the number of times, if any, the statements are executed" (Verilog-AMS 2023, 5.9.1).
    ///
    /// The count is lowered once, in the block in front of the loop, as the integer that
    /// inference has made of it (4.2.1.1). The head of the loop holds the number of passes
    /// that are left: a phi of the count, from the block in front, and of one less than
    /// itself, from the end of the body. The loop is left when no pass is left, so zero or
    /// a negative count makes no pass.
    ///
    /// The passes that are left are a value and not a place (as a variable is): no
    /// statement can assign them, so nothing that the body does to the variables of the
    /// count changes the number of passes. Nor are they an output or a state of the
    /// module, and being an integer they have no derivative. The phi is built here by hand
    /// for that reason: its two edges are known as soon as the body is lowered.
    fn lower_repeat(&mut self, count: ExprId, body: StmtId) {
        let count = self.lower_expr(count);
        let front = self.ctx.current_block();

        let loop_head = self.ctx.create_block();
        let loop_body_head = self.ctx.create_block();
        let loop_end = self.ctx.create_block();

        self.ctx.ins().jump(loop_head);
        self.ctx.switch_to_block(loop_head);

        let left = self.ctx.ins().phi(&[(front, count)]);
        let cond = self.ctx.ins().igt(left, ZERO);
        self.ctx.ins().br_loop(cond, loop_body_head, loop_end);
        self.ctx.seal_block(loop_body_head);

        self.ctx.switch_to_block(loop_body_head);
        // `break` leaves the loop; `continue` ends a pass, which is counted: it jumps to
        // the block that counts, made by the first `continue` (5.11)
        self.ctx.loops.push(LoopTargets { break_to: loop_end, continue_to: None });
        self.lower_stmt(body);
        if let Some(count_pass) = self.ctx.loops.pop().unwrap().continue_to {
            self.ctx.ins().jump(count_pass);
            self.ctx.switch_to_block(count_pass);
            self.ctx.seal_block(count_pass);
        }
        let next = self.ctx.ins().isub(left, ONE);
        let back = self.ctx.current_block();
        self.ctx.ins().jump(loop_head);

        let phi = self.ctx.dfg().value_def(left).unwrap_inst();
        self.ctx.dfg_mut().insert_phi_edge(phi, back, next);
        self.ctx.seal_block(loop_head);
        self.ctx.seal_block(loop_end);

        self.ctx.switch_to_block(loop_end);
    }

    /// The flow probes of the module: the branches whose flow is read and that nothing
    /// contributes to.
    ///
    /// "If no value is specified for either the potential or the flow, the branch is a
    /// probe. If the flow of the branch appears in an expression anywhere in the module,
    /// the branch is a flow probe, otherwise the branch is a potential probe." and "The
    /// branch potential of a flow probe is zero (0)." (Verilog-AMS 2023, 5.4.2.1)
    ///
    /// Each of them has a potential of zero at the end of the analog block, where all the
    /// probes and all the contributions of the module are known: it is the branch of
    /// `V(a, b) <+ 0;` in every instance. One that has reached no probe of the flow has the
    /// one node, and one that has reached one has the branch, with its flow as an unknown
    /// (see `PlaceKind::FlowRead`).
    ///
    /// A branch with a contribution somewhere in the module is a source, also in an
    /// instance that reaches none of them: "If a value is not assigned to a branch, and it
    /// is not a probe branch, the branch flow is set to zero (0)." (5.4.4)
    pub(crate) fn lower_flow_probes(&mut self) {
        let probes: Vec<BranchWrite> = self
            .ctx
            .places
            .iter()
            .filter_map(|kind| match *kind {
                PlaceKind::FlowRead(branch) => Some(branch),
                _ => None,
            })
            .collect();
        for branch in probes {
            if !self.ctx.contributes_to(branch) {
                self.contribute_value(true, branch, F_ZERO, true);
            }
        }
    }

    fn contribute(&mut self, voltage_src: bool, write: BranchWrite, rhs: ExprId) {
        let is_zero = self.body.get_expr(rhs).is_zero();
        let rhs = self.lower_expr(rhs);
        self.contribute_value(voltage_src, write, rhs, is_zero)
    }

    /// Stamps `rhs_value` into `write`'s branch as a contribution, exactly like
    /// `V(write) <+ rhs_value` (or `I(write) <+ rhs_value` for current contributions),
    /// but taking an already-lowered MIR value instead of an `ExprId`. Used both by
    /// `contribute` (normal `<+` statements) and by indirect branch assignment, which
    /// contributes a fresh implicit unknown instead of an evaluated expression.
    fn contribute_value(
        &mut self,
        voltage_src: bool,
        mut write: BranchWrite,
        rhs: Value,
        is_zero: bool,
    ) {
        // Both ends of the branch are the reference node: nets that are declared ground, or
        // one such net alone ("The node associated with the net will be the global reference
        // node in the circuit.", Verilog-AMS 2023, 3.6.4). What flows from the reference
        // node to itself is in no equation.
        //
        // A source of potential on a branch that is declared there has its equation, as on
        // a branch from a net to itself: no potential is across it, and
        // `V(bg) <+ r * I(bg) + e;` has -e / r in `I(bg)`. (It was left out as well, and
        // `I(bg)` read zero. The unnamed branch there has no flow that a probe could name.)
        let (hi, lo) = write.nodes(self.ctx.db);
        if self.ctx.node(hi).is_none() && lo.map_or(true, |lo| self.ctx.node(lo).is_none()) {
            let source_of_potential = voltage_src && !is_zero;
            if !(source_of_potential && matches!(write, BranchWrite::Named(_))) {
                return;
            }
        }

        let mut negate = false;
        if let BranchWrite::Unnamed { hi, lo } = &mut write {
            self.lower_contribute_unnamed_branch(&mut negate, hi, lo, voltage_src)
        }
        self.ctx.def_place(PlaceKind::IsVoltageSrc(write), voltage_src.into());
        if voltage_src && is_zero {
            // Nothing that is contributed to the branch behind it changes this but a flow
            // of zero: see `PlaceKind::IsVoltageSrcOrTie`
            self.ctx.def_place(PlaceKind::IsTie(write), TRUE);
        } else if !voltage_src && is_zero {
            // "if (closed) V(p,n) <+ 0; else I(p,n) <+ 0;" (Verilog-AMS 2023, 5.6.1.3): a
            // flow of zero is the statement of an open switch, and behind a potential of
            // zero it takes the hint back (`LoweringCtx::opened`)
            self.ctx.def_place(PlaceKind::IsTie(write), FALSE);
            if !self.ctx.opened.contains(&write) {
                self.ctx.opened.push(write);
            }
        } else if voltage_src && !self.ctx.potentials.contains(&write) {
            self.ctx.potentials.push(write);
        }
        // a potential that is not the literal zero makes the branch a source of potential,
        // and a flow discards it; a potential of zero adds nothing to what the branch is
        if !(voltage_src && is_zero) {
            self.ctx.def_place(PlaceKind::PotentialContributed(write), voltage_src.into());
        }

        let (mut hi, mut lo) = write.nodes(self.ctx.db);
        if voltage_src && is_zero {
            if matches!(write, BranchWrite::Named(_)) {
                self.lower_contribute_unnamed_branch(&mut negate, &mut hi, &mut lo, voltage_src)
            }
            // TODO: make this a place instead?
            let call = self.ctx.call(CallBackKind::CollapseHint(hi, lo), &[]);
            self.ctx.hints.push((write, hi, lo, call));
            self.ctx.intern.hint_calls.push((write, call));
            if !self.ctx.intern.ties.contains(&write) {
                self.ctx.intern.ties.push(write);
            }
        }

        self.ctx.def_place(
            PlaceKind::Contribute { dst: write, reactive: false, voltage_src: !voltage_src },
            F_ZERO,
        );

        if rhs == F_ZERO {
            return;
        }

        let place = PlaceKind::Contribute { dst: write, reactive: false, voltage_src };
        let old = self.ctx.use_place(place);
        let new = if negate {
            self.ctx.ins().fsub(old, rhs)
        } else if old == F_ZERO {
            rhs
        } else {
            self.ctx.ins().fadd(old, rhs)
        };
        self.ctx.def_place(place, new);
    }

    /// Lowers an indirect branch assignment `<dst> : <constraint_lhs> == <constraint_rhs>;`.
    ///
    /// Introduces one new free unknown `u`, contributes it into `branch` exactly like a
    /// normal `<+` contribution (reusing `contribute_value`, so the backend's existing
    /// voltage-src/current-src stamping - including automatic implicit current-unknown
    /// augmentation for voltage contributions - applies unchanged), and adds an implicit
    /// equation enforcing `constraint_lhs - constraint_rhs == 0`, which is solved for `u`.
    fn indirect_contribute(
        &mut self,
        voltage_src: bool,
        branch: BranchWrite,
        constraint_lhs: ExprId,
        constraint_rhs: ExprId,
    ) {
        let idx = self.ctx.intern.indirect_branch_equations.len() as u32;
        let (eq, u) = self.ctx.implicit_equation(crate::ImplicitEquationKind::IndirectBranch(idx));
        self.ctx.intern.indirect_branch_equations.push(eq);

        self.contribute_value(voltage_src, branch, u, false);

        let lhs = self.lower_expr(constraint_lhs);
        let rhs = self.lower_expr(constraint_rhs);
        let residual = self.ctx.ins().fsub(lhs, rhs);
        self.ctx.def_resist_residual(residual, eq);
    }

    fn lower_contribute_unnamed_branch(
        &mut self,
        negate: &mut bool,
        hi: &mut Node,
        lo: &mut Option<Node>,
        voltage_src: bool,
    ) {
        let hi_ = self.ctx.node(*hi);
        let lo_ = lo.and_then(|lo| self.ctx.node(lo));
        (*hi, *lo) = match (hi_, lo_) {
            (Some(hi), None) => (hi, None),
            (None, Some(lo)) => {
                *negate = true;
                (lo, None)
            }
            (Some(hi), Some(lo)) => {
                // The unnamed branch between two nets is one branch, with the direction of
                // its first contribution or of the first probe of its flow (see
                // `LoweringCtx::nodes`). The branch from lo to hi is that branch where it
                // has a contribution already, or where it has none in either direction and
                // its flow was read from lo to hi: a contribution from hi to lo is the
                // negative one from lo to hi.
                let forward = BranchWrite::Unnamed { hi, lo: Some(lo) };
                let reverse = BranchWrite::Unnamed { hi: lo, lo: Some(hi) };
                let flow = |hi, lo| ParamKind::Current(CurrentKind::Unnamed { hi, lo: Some(lo) });
                let negate_known = self.ctx.contributes_to(reverse)
                    || (!self.ctx.contributes_to(forward)
                        && self.ctx.get_param(flow(lo, hi)).is_some()
                        && self.ctx.get_param(flow(hi, lo)).is_none());
                if negate_known {
                    *negate = true;
                    (lo, Some(hi))
                } else {
                    let param_kind = if voltage_src {
                        ParamKind::Voltage { hi, lo: Some(lo) }
                    } else {
                        ParamKind::Current(CurrentKind::Unnamed { hi, lo: Some(lo) })
                    };
                    self.ctx.use_param(param_kind);
                    (hi, Some(lo))
                }
            }
            (None, None) => unreachable!(),
        };
    }
}
