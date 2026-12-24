#pragma once

#ifndef NO_STD
#include <stdbool.h>
#include <stdint.h>
#include <stdio.h>
#endif


#define OSDI_VERSION_MAJOR_CURR 0
#define OSDI_VERSION_MINOR_CURR 5

#define PARA_TY_MASK 3
#define PARA_TY_REAL 0
#define PARA_TY_INT 1
#define PARA_TY_STR 2
#define PARA_KIND_MASK  (3 << 30)
#define PARA_KIND_MODEL (0 << 30)
#define PARA_KIND_INST  (1 << 30)
#define PARA_KIND_OPVAR (2 << 30)

#define ACCESS_FLAG_READ 0
#define ACCESS_FLAG_SET 1
#define ACCESS_FLAG_INSTANCE 4

#define JACOBIAN_ENTRY_RESIST_CONST 1
#define JACOBIAN_ENTRY_REACT_CONST 2
#define JACOBIAN_ENTRY_RESIST 4
#define JACOBIAN_ENTRY_REACT 8
#define JACOBIAN_ENTRY_RESIST_WEAK_CONST 16
#define JACOBIAN_ENTRY_REACT_WEAK_CONST 32

#define CALC_RESIST_RESIDUAL 1
#define CALC_REACT_RESIDUAL 2
#define CALC_RESIST_JACOBIAN 4
#define CALC_REACT_JACOBIAN 8
#define CALC_NOISE 16
#define CALC_OP 32
#define CALC_RESIST_LIM_RHS 64
#define CALC_REACT_LIM_RHS 128
#define ENABLE_LIM 256
#define INIT_LIM 512
#define ANALYSIS_NOISE 1024
#define ANALYSIS_DC 2048
#define ANALYSIS_AC 4096
#define ANALYSIS_TRAN 8192
#define ANALYSIS_IC 16384
#define ANALYSIS_STATIC 32768
#define ANALYSIS_NODESET 65536
#define INITIAL_STEP 131072
#define FINAL_STEP 262144
#define SCHEDULES_EVENTS 524288

#define EVAL_RET_FLAG_LIM 1
#define EVAL_RET_FLAG_FATAL 2
#define EVAL_RET_FLAG_FINISH 4
#define EVAL_RET_FLAG_STOP 8

#define INIT_HIDDEN_STATE 1

#define LOG_LVL_MASK 7
#define LOG_LVL_DEBUG 0
#define LOG_LVL_DISPLAY 1
#define LOG_LVL_INFO 2
#define LOG_LVL_WARN 3
#define LOG_LVL_ERR 4
#define LOG_LVL_FATAL 5
#define LOG_FMT_ERR 16

/*
 * The log function and the entries of the file tasks. They are found by
 * name, as global pointers of the library, and are no part of the
 * descriptor.
 *
 * Every library has the global pointer
 *   void (*osdi_log)(void *handle, char *msg, uint32_t lvl);
 * with the value NULL. The simulator sets it when it loads the library.
 * handle is the pointer that the simulator passed to the function of the
 * library that makes the call (setup_model(), setup_instance(), eval());
 * the library does not read what it points to. lvl is one of LOG_LVL_* and
 * may have LOG_FMT_ERR. Without LOG_FMT_ERR msg is the text, allocated with
 * malloc() by the library for the simulator: the simulator frees it with
 * free() (if it shares the C runtime of the library), and nobody else does.
 * With LOG_FMT_ERR the library could not make the text: msg is a format
 * string of the library itself, which the simulator must not free.
 *
 * The file tasks (Verilog-AMS 2023, 9.5): $fopen, $fclose, $fdisplay,
 * $fwrite, $fstrobe, $fmonitor and $fdebug. The simulator owns the files:
 * it opens and closes them, knows which descriptor is which file, and
 * decides when a text is written ("the file write operations shall not be
 * performed unless the iteration is accepted", 9.5.9). The library keeps no
 * file, no table and no text. A library with a file task that can run has
 * three more global pointers with the value NULL, which the simulator sets
 * as it sets osdi_log; a library without a file task has none of the three
 * symbols:
 *   uint32_t (*osdi_fopen)(void *handle, const char *name, const char *type);
 *   void (*osdi_fclose)(void *handle, uint32_t descriptor);
 *   void (*osdi_fwrite)(void *handle, uint32_t descriptor, char *msg,
 *                       uint32_t lvl);
 * - osdi_fopen: name is the name of the file as the module has it. type is
 *   NULL for $fopen(name), which asks for a multichannel descriptor, and the
 *   type string ("w", "a", "r+" ...) for $fopen(name, type), which asks for
 *   a file descriptor. Both strings are valid during the call only. What
 *   the function returns is the value of $fopen in the module, bit for bit;
 *   0 says that the file was not opened.
 * - osdi_fclose: descriptor is the argument of $fclose.
 * - osdi_fwrite: descriptor is the first argument of the task. msg is the
 *   text that the display task of the same name without f makes of the
 *   other arguments, with its line end: $fwrite has none, a task without
 *   further arguments is a line end alone, and $fwrite without them the
 *   empty text. lvl is LOG_LVL_DISPLAY for $fdisplay, $fwrite, $fstrobe and
 *   $fmonitor: the simulator writes the text only if the iteration is
 *   accepted. It is LOG_LVL_DEBUG for $fdebug: the text is written at once.
 *   No other bit of lvl is set. msg is allocated with malloc() for the
 *   simulator, which frees it, as the text of osdi_log without LOG_FMT_ERR.
 *   Where the text cannot be made (it is too long for the C library, or
 *   there is no memory) the library does not call.
 * What the library promises: one call for each execution of the statement,
 * in the function of the library in which the statement runs (eval() for a
 * statement of the analog block), with the handle of that call and with the
 * descriptor exactly as the module has it. The library does not interpret
 * a descriptor (multichannel descriptors that are or-ed together and bit 31
 * arrive as they are, and so do 0, a descriptor that is not open and the
 * standard output, bit 0 of 9.5.1: what is done with them is the
 * simulator's), does not remember what is open and neither merges nor
 * leaves out a call. A module that runs $fopen in every evaluation
 * therefore calls osdi_fopen in every eval(); so does the statement of
 * `@(initial_step)` in a module with MODULEFLAG_COMPACT.
 * A simulator without such an entry leaves the pointer NULL. The library
 * tests each pointer before each call: $fopen is 0 then, and $fclose and
 * the tasks that write do nothing.
 *
 * $monitor and $fmonitor (Verilog-AMS 2023, 9.4.1 and 9.5.2) show their
 * text for an accepted step only "if the variable or an expression in the
 * argument list changes value compared with the last accepted step". Which
 * step is accepted and what a task showed last is the simulator's
 * knowledge: the simulator compares and remembers, the library keeps
 * nothing. A library in which such a task can run in eval() has one more
 * global pointer with the value NULL, which the simulator sets as it sets
 * osdi_log; a library without such a task has no such symbol:
 *   void (*osdi_monitor)(void *handle, uint32_t file, uint32_t descriptor,
 *                        char *msg, uint32_t site, const void *key,
 *                        uint32_t key_len);
 * The library calls it once for each execution of the task in eval(), in
 * the place of the call that $strobe or $fstrobe makes, never beside it:
 * - file is 0 for $monitor and 1 for $fmonitor. descriptor is the first
 *   argument of $fmonitor as the module has it, and 0 for $monitor.
 * - msg is the text that $strobe makes of the arguments, with its line
 *   end, allocated with malloc() for the simulator, which frees it in
 *   every case, also when it drops the text.
 * - site is the number of the task in the module, counted from 0 and fixed
 *   when the module is compiled. Every copy that the compiler makes of a
 *   task has a number of its own: a task in an analog function for each
 *   call of the function, a task in a loop over a genvar for each turn, a
 *   task of a module that is instantiated inside the module for each
 *   instance. A task in a loop that runs when the module runs is one site
 *   that is called several times in one eval(), in the order of execution.
 *   A simulator need not see every number: a $monitor that the set-up
 *   runs (see below) and a task that the compiler removes have one too.
 * - key and key_len are what the simulator compares: key_len bytes at key,
 *   valid during the call only. key_len may be 0, and key may be NULL then.
 *   Two calls of a site have the same key_len and the same bytes exactly
 *   when no value of the argument list changed, an argument that is
 *   $abstime itself left out ("with the exception of the $abstime or
 *   $realtime system functions", 9.4.1). The simulator compares the bytes
 *   and never reads them: what they are is the library's own matter and
 *   may change without a change of this contract. Today they are the
 *   values of the list in their order, without each argument that is
 *   $abstime itself, each as the format takes it (an integer under %g is
 *   the real of that value): a real as its 8 bytes, with -0 as +0 and
 *   every NaN as one NaN, an integer as its 4 bytes, a string as its bytes
 *   and a NUL,
 *   in the byte order of the machine, with nothing between them and
 *   nothing for a literal format string, a null argument and %m. An
 *   expression that contains $abstime is a value like any other. Reals
 *   that differ in one bit differ. For $fmonitor the 4 bytes of the
 *   descriptor stand in front, so that a task whose descriptor now names
 *   another file counts as changed and writes its line there.
 * What a simulator that sets the entry is to do with a call: hold it like
 * a display text until the step is accepted. At acceptance, for each held
 * call in the order of the calls: its identity is the instance, site, and
 * how many calls of this site came before it in the same eval(). If no key is
 * stored for that identity, or the stored key differs in its length or in
 * a byte, msg is printed (written to descriptor if file is 1) and the key
 * is stored; otherwise msg is dropped. So a task shows its text at the
 * first accepted step of an analysis that reaches it and then where a
 * value changed, and a task without arguments shows one line. descriptor
 * is no part of the identity. A rejected step, an iteration of a homotopy
 * and a point that did not converge store nothing; their calls are
 * dropped. A task that a step does not reach keeps its stored key. Where
 * more than one eval() prints at one accepted point (an evaluation after
 * an event), the comparison is made and the key stored at each of them.
 * The stored keys are forgotten where an analysis starts, not where a
 * stopped transient goes on. A DC sweep keeps them from point to point,
 * each point being an accepted step; the operating point inside ac, noise,
 * pz and tf is the one accepted point of that analysis. The entry may be
 * called from several threads at once for different instances, as
 * osdi_log is.
 * A simulator that knows nothing of this leaves the pointer NULL. The
 * library tests the pointer before each call, and where it is NULL it
 * makes the call that it made before there was such an entry:
 * osdi_log(handle, msg, LOG_LVL_DISPLAY) for $monitor and
 * osdi_fwrite(handle, descriptor, msg, LOG_LVL_DISPLAY) for $fmonitor
 * (nothing where that pointer is NULL too). The text is then shown for
 * every accepted step, as that of $strobe. Where the text cannot be made,
 * or there is no memory for a key with a string, the library does what
 * $strobe and $fstrobe do where the text cannot be made, with the entry
 * and without it.
 * A $monitor that the compiler moves to the set-up, as it moves a $strobe
 * (the set-up knows its arguments and whether the task is reached: a
 * constant or a parameter outside a condition on a potential, for example,
 * but not analysis() or a $simparam() that an evaluation reads), gives its
 * text through osdi_log in setup_instance() or setup_model(): osdi_monitor
 * is called from eval() only. $fmonitor runs in eval()
 * whatever its arguments are, as the other file tasks do. Nothing else of
 * the interface changes with this entry: no field of the descriptor, no
 * version, no value and no bit of lvl.
 */

#define INIT_ERR_OUT_OF_BOUNDS 1

#define ATTR_TYPE_STR 0
#define ATTR_TYPE_INT 1
#define ATTR_TYPE_REAL 2

#define DOMAIN_NOT_GIVEN 0 
#define DOMAIN_DISCRETE 1
#define DOMAIN_CONTINUOUS 2

#define NOISE_TYPE_WHITE 0
#define NOISE_TYPE_FLICKER 1
#define NOISE_TYPE_TABLE 2

#define MODULEFLAG_ABSTIME 1
#define MODULEFLAG_HIDDEN_STATE 2
#define MODULEFLAG_INITIAL_STEP 4
#define MODULEFLAG_FINAL_STEP 8
#define MODULEFLAG_COMPACT 16
#define MODULEFLAG_REACT_REF 32

#define EVENT_CROSS 0
#define EVENT_ABOVE 1
#define EVENT_TIMER 2
#define EVENT_ABSDELTA 3
#define EVENT_NAMED 4

typedef struct OsdiLimFunction {
  char *name;
  uint32_t num_args;
  void *func_ptr;
}OsdiLimFunction;

/* names_str may hold "instance", the name of the instance for which the
 * function is called (the empty string, or no such entry, where there is
 * none): %m in the text of a display task or of a file task prints it, and
 * the name of the module where there is none. The module itself writes the
 * levels below that instance behind it (an instance inside the module, an
 * analog function, a named block).
 * A text of vals_str need only be valid during the call that it is given
 * to (setup_model(), setup_instance() or eval()). What $simparam$str gives
 * a module is the library's own copy of the text. */
typedef struct OsdiSimParas {
  char **names;
  double *vals;
  char **names_str;
  char **vals_str;
}OsdiSimParas;

typedef struct OsdiSimInfo {
    OsdiSimParas paras;
    double abstime;
    double *prev_solve;
    double *prev_state;
    double *next_state;
    uint32_t flags;
    double dt;
}OsdiSimInfo;

typedef union OsdiInitErrorPayload {
  uint32_t parameter_id;
}OsdiInitErrorPayload;

typedef struct OsdiInitError {
  uint32_t code;
  OsdiInitErrorPayload payload;
}OsdiInitError;

typedef struct OsdiInitInfo {
  uint32_t flags;
  uint32_t num_errors;
  OsdiInitError *errors;
  uint32_t entity_seed;
}OsdiInitInfo;

typedef struct OsdiNodePair {
  uint32_t node_1;
  uint32_t node_2;
}OsdiNodePair;

typedef struct OsdiJacobianEntry {
  OsdiNodePair nodes;
  uint32_t react_ptr_off;
  uint32_t flags;
}OsdiJacobianEntry;

typedef struct OsdiJacobianValue {
  uint32_t resist_flags;
  uint32_t react_flags;
  uint32_t resist_off;
  uint32_t react_off;
}OsdiJacobianValue;

typedef struct OsdiNode {
  char *name;
  char *units;
  char *residual_units;
  uint32_t resist_residual_off;
  uint32_t react_residual_off;
  uint32_t resist_limit_rhs_off;
  uint32_t react_limit_rhs_off;
  bool is_flow;
}OsdiNode;

typedef struct OsdiParamOpvar {
  char **name;
  uint32_t num_alias;
  char *description;
  char *units;
  uint32_t flags;
  uint32_t len;
}OsdiParamOpvar;

typedef struct OsdiNoiseSource {
  char *name;
  OsdiNodePair nodes;
}OsdiNoiseSource;

typedef struct OsdiAbsDelay {
  uint32_t y_node;
  uint32_t z_node;
  uint32_t td_offset;
  uint32_t maxdelay_offset;
} OsdiAbsDelay;

typedef struct OsdiTransition {
  uint32_t tbegin_offset;
  uint32_t tr_offset;
  uint32_t tf_offset;
  uint32_t time_tol_offset;
  uint32_t input_pending_offset;
  uint32_t input_accepted_offset;
  uint32_t output_offset;
} OsdiTransition;

/*
 * An entry of the events table. It is a monitored event: one call of an
 * event function (cross, above, timer, absdelta) in an event expression
 * @(...), or a named event (EVENT_NAMED, see below). The module describes
 * the event, the simulator schedules it. An event control that is never
 * reached (`if (0) begin @(cross(...)) ...; end`) has no entry: the table
 * is that of the module without the statement.
 *
 * The module hides what is monitored and what the event does. Every eval()
 * stores the arguments of the event function as doubles at args_offset, in
 * the order of the Verilog-AMS LRM (an event control is never conditional):
 *   EVENT_CROSS     expr, dir, time_tol, expr_tol, enable
 *   EVENT_ABOVE     expr, time_tol, expr_tol, enable
 *   EVENT_TIMER     start_time, period, time_tol, enable
 *   EVENT_ABSDELTA  expr, delta, time_tol, expr_tol, enable
 * Bit i of args_given is set if argument i was given in the source. An
 * argument that was not given is stored as 0, the simulator applies the
 * default of the LRM. A null argument (two adjacent commas, as dir in
 * cross(expr, , time_tol)) is an argument that was not given: its bit in
 * args_given is clear, its slot holds 0 and is not read. num_args is the
 * number of stored arguments: the argument slots of the kind (5, 4, 4, 5
 * above), whatever the call gives. A module compiled for a later LRM may
 * store more arguments or use a new kind.
 *
 * The simulator hides when an event occurs and how the time point is placed
 * (detection, interpolation, step control, tolerances that are not given,
 * behaviour in other analyses). It owns the int32 at trigger_offset: it
 * clears it before the first eval() and sets it nonzero for every eval() of
 * a point at which the event occurs. eval() only reads it and executes the
 * statement of the event control if the trigger of one of its events is
 * nonzero (or one of its global events is active). The trigger should not
 * change between the iterations of one solution. The simulator may set it
 * while it solves the point or only for one more eval() of the solved point
 * before accept(): what the statement assigns is kept by accept() in both
 * cases. The module neither detects events nor controls the time step.
 *
 * An event can occur at a point where no time passes. EVENT_ABOVE occurs in
 * an operating point if expr is positive there, and at a point of a DC
 * sweep if expr has crossed zero from below since the point before (in a
 * transient it occurs when expr crosses zero from below). Whether it does
 * is known once the point is solved, and what the statement assigns has to
 * be part of that solution. The simulator therefore solves such a point
 * first with the trigger clear and, if the event occurs, again with the
 * trigger set, and keeps it set for every later eval() of that point (the
 * linearization for a small-signal analysis is one). An event occurs once
 * at a point. The module does the same in every analysis and does not know
 * that a point is solved twice.
 *
 * What a crossing is when expr is exactly zero at a point is part of the
 * detection and so the simulator's. Recommended: an event is a change of
 * sign and zero is not a sign. An expression that touches zero and turns
 * back then has no event, and rising and falling crossings alternate.
 *
 * Named events (Verilog-AMS LRM 5.10.4): `event a;` declares one, the
 * statement `-> a;` in the statement of an event control triggers it, and
 * `@(a)` waits for it.
 *   EVENT_NAMED     raised
 * Each named event that some statement waits for is one entry of the
 * events table: kind EVENT_NAMED, num_args 1, args_given 1, and the usual
 * trigger. All `@(a)` of the module share the one entry and its trigger
 * (an `@(a)` that is never reached is none of them).
 * Argument 0 is raised, a double like every argument: the module writes it
 * in every eval(), nonzero if a `-> a` statement ran in that evaluation,
 * zero otherwise. A named event that is triggered but that nothing waits
 * for has no entry and its trigger statement does nothing. A named event
 * that is waited for but never triggered has an entry whose raised is
 * always 0. The module does not decide when a named event occurs. It only
 * reports raised and reads the trigger: the statement of `@(a)` runs if
 * the trigger is nonzero, as for every other entry, and the statement of
 * `@(a or cross(...))` if the trigger of either entry is, once.
 *
 * Rule for the simulator. A named event occurs at a point at which a
 * statement that ran there raised it. "Ran there" means: in the event
 * evaluation of an accepted time point, or in the solve of an operating
 * point / sweep point (where `@(initial_step) -> a;` or the statement of
 * an above() can raise it).
 * - At an accepted time point: after the event evaluation the simulator
 *   reads raised of every named event. For those that are raised and have
 *   not occurred at this point yet it evaluates once more, with exactly
 *   their triggers set and every other trigger clear, and repeats this
 *   while new named events are raised. A named event occurs at most once
 *   at a point, so a ring of events ends. Each of these evaluations is an
 *   event evaluation like the first one: accept() keeps what its
 *   statements assigned, and the simulator calls it before the next
 *   eval() of the point, which then starts from that state. Without that
 *   accept() the next eval() starts once more from the state before the
 *   point, and what the statements of the evaluation before assigned is
 *   lost.
 *   What accept() reports has to be read after each of these calls, and
 *   each gets the dt and the time of the point (dt is the step that led to
 *   the point, not 0, although no time passes between these evaluations):
 *   accept() clears tbegin, the start time, of a transition() whose input
 *   did not change since the accept() before (and when dt is 0), so a
 *   simulator that looks only after the last accept() of the point never
 *   sees a transition that the first evaluation posted.
 *   The eval() that follows one of these accept() calls is at the time of
 *   the state that was just accepted: no time has passed since. The
 *   simulator tells it dt = DBL_MIN (the smallest positive normal double)
 *   and neither INITIAL_STEP nor FINAL_STEP, whose statements ran in the
 *   first evaluation of the point. With the step as dt a slew() moves a
 *   second step from the accepted state; with dt = 0 the module takes the
 *   point for one without time, and slew() and transition() return their
 *   input.
 * - In an operating point / sweep point: the same idea in the form above()
 *   already has there. The point is solved again with the triggers of the
 *   raised named events set in addition to those already set, until no new
 *   one is raised.
 * - An evaluation with FINAL_STEP (the simulator tells the module that the
 *   analysis has reached its last point) is an event evaluation of that
 *   point: the rule for an accepted time point applies to what it raises.
 * The statements of every `@(a)` therefore run once at that point,
 * wherever they stand in the text. A module compiled as a compact model
 * (MODULEFLAG_COMPACT) runs the statements of its global events in every
 * evaluation, so with `@(initial_step) -> a;` raised of a is nonzero after
 * every one of them.
 *
 * Global events and the module flags. Three flags of a module are easily
 * taken for one another:
 * - MODULEFLAG_INITIAL_STEP and MODULEFLAG_FINAL_STEP say that the analog
 *   block has a statement that waits for `@(initial_step)` or
 *   `@(final_step)`. They are taken from the source, so they are also set
 *   for a statement that is never reached (`if (0) begin @(initial_step)
 *   ...; end`).
 * - MODULEFLAG_COMPACT says how such a statement runs. Clear: the statement
 *   runs only in an eval() whose flags have INITIAL_STEP or FINAL_STEP, and
 *   for an event with a list of analyses (`@(initial_step("tran"))`) only
 *   if the analysis of that eval() is one of the list. Set: the statement
 *   runs in every evaluation, and the module does not read INITIAL_STEP and
 *   FINAL_STEP.
 * - MODULEFLAG_HIDDEN_STATE says that the module keeps a value from one
 *   time point to the next and needs accept(). It says nothing about the
 *   global events: a module with MODULEFLAG_COMPACT clear waits for
 *   INITIAL_STEP and FINAL_STEP with hidden state and without.
 * The simulator therefore sets INITIAL_STEP by MODULEFLAG_INITIAL_STEP set
 * and MODULEFLAG_COMPACT clear, and FINAL_STEP likewise. It sets
 * INITIAL_STEP in the eval() calls that solve the first point of an
 * analysis (Verilog-AMS 2023, Table 5-1: the operating point of an
 * analysis that has one, the first point of a DC sweep) and in none of a
 * later point; where that point is evaluated again for events (see above),
 * not in these further evaluations.
 *
 * A simulator that schedules the events of the table sets SCHEDULES_EVENTS
 * in the flags of every eval(). A module with at least one event that is
 * evaluated without it reports this through osdi_log at LOG_LVL_WARN, once
 * per module: the first such eval() of any of its instances reports, for as
 * long as the library is loaded, and of the threads that evaluate instances
 * at the same time exactly one does. The message contains the module name
 * and the words "does not schedule":
 *   module 'm': this simulator does not schedule monitored events (cross,
 *   above, timer, absdelta, named events); the statements they guard never
 *   run
 * Like every message without LOG_FMT_ERR it is allocated with malloc(), so
 * a simulator that frees its messages can free it. The module then goes on
 * as before (triggers clear, statements do not run). It is a warning, not
 * an error: a `@(cross(...)) ;` that only asks for a time point is still a
 * usable model without it. A simulator that never sets unknown flag bits
 * gets the warning with no change on its side.
 *
 * A simulator that sets the flag but does not schedule the events of some
 * kind must not run a module that uses that kind: its events would never
 * occur.
 *
 * Hidden state in a module compiled as a compact model. The time integral
 * with a reset, idt(expr, ic, assert), keeps one double per call site, its
 * offset, as hidden state, also in a module compiled as a compact model:
 * such a module has MODULEFLAG_COMPACT and MODULEFLAG_HIDDEN_STATE both set
 * and needs accept() after every accepted time point like any module with
 * hidden state. MODULEFLAG_COMPACT still says how the global events run
 * (their statements run in every evaluation).
 * Without accept() the offset is lost: the result is ic while assert is
 * nonzero, and when the reset ends it goes on from the value it had before
 * the reset. A module with such an integral finds out that accept() is not
 * called from the times of its evaluations. A simulator that calls accept()
 * for every accepted time point evaluates at a time later than every time
 * before at most once between two calls (a rejected time point is tried
 * again at an earlier time). The second such eval() without an accept() in
 * between reports through osdi_log at LOG_LVL_WARN, once per module, in the
 * way described above for events. The message contains the module name and
 * the words "does not call accept()":
 *   module 'm': this simulator does not call accept(), so the module keeps
 *   nothing from one time point to the next; idt(expr, ic, assert) goes on
 *   from the value it had before the reset when a reset ends
 * The module then goes on as before. The two values it keeps for this (the
 * latest time, the number of new times since accept()) are behind the
 * event slots of the instance and are set to 0 by setup_instance() with
 * INIT_HIDDEN_STATE.
 */
typedef struct OsdiEvent {
  uint32_t kind;
  uint32_t num_args;
  uint32_t args_given;
  uint32_t args_offset;
  uint32_t trigger_offset;
} OsdiEvent;

/*
 * Reference of a stored quantity (MODULEFLAG_REACT_REF, react_ref_off).
 *
 * The value that a module stores for a node, its reactive residual q, can
 * carry a part that means nothing for the result. The unknown of
 * idt(expr, ic, assert) is a running integral that a reset does not set
 * back: it grows by one swing of the result with every reset, and the
 * result is the unknown minus an offset that the module keeps. The unknown
 * of idtmod() is not wrapped: it grows by the modulus with every period,
 * and the result is the unknown minus a whole number of moduli. A simulator
 * that takes a tolerance from the size of q, or of the unknown, loosens it
 * as that part grows.
 *
 * A module with MODULEFLAG_REACT_REF (32) set has the member react_ref_off,
 * the last member of the descriptor after events: an array with one entry
 * for every node. An entry is the offset in the instance data of a double
 * r, the reference of that node, or UINT32_MAX. Without the flag no node
 * has a reference: the member is NULL, or missing in a module compiled
 * before it existed, and a simulator reads it only if the flag is set and
 * the descriptor is long enough (OSDI_DESCRIPTOR_SIZE).
 *
 * - The compiler gives an entry only to an internal node whose reactive
 *   residual is its unknown itself (the unknown of an implicit equation).
 *   For such a node r is also the reference of the unknown x: only q - r
 *   and x - r are meaningful as sizes.
 * - eval() writes r whenever it writes the reactive residual of the node
 *   (CALC_REACT_RESIDUAL); q and r of one eval() belong together. The entry
 *   is the copy that eval() writes. accept() does not touch it and nothing
 *   is kept in it from one eval() to the next: the simulator copies r where
 *   it copies q.
 * - Where the simulator takes a tolerance from the size of q or of x (the
 *   tolerance of the truncation error, the convergence test of the node) it
 *   should take it from |q - r| and |x - r|. q itself, the differences of q
 *   between time points, its derivative and the equations are not affected.
 *   r can change from one time point to the next (a reset, an event
 *   statement) while q is continuous.
 * - q - r is the difference of two numbers of the size of q, so the
 *   tolerance of q cannot be smaller than the rounding of q: a simulator
 *   keeps its tolerance on q above a small multiple of that rounding (of
 *   the order of 1e-12 |q|) whatever |q - r| is. The same holds for x and
 *   a tolerance that is taken from |x - r|: below the rounding of x an
 *   iteration could only pass by repeating bit for bit. The two floors
 *   need not be the same multiple. The floor on x decides how early an
 *   iteration is accepted, so it should stay close to the rounding of x:
 *   the ngspice fork uses 1e-14 |x| there and 1e-12 |q| for the truncation
 *   error (with 1e-12 |x| a result of the order 1 beside an x of 1e10 had
 *   3.7 times the error).
 * - Writing r advances no state and does not change the order of
 *   evaluations. A simulator that ignores the member solves the same
 *   equations with the tolerances it had before.
 * - An entry of a terminal, should a module have one, applies to q only
 *   (the unknown of a terminal is shared with other devices). An entry of a
 *   node without a reactive residual is ignored.
 *
 * What r is. For idt(expr, ic, assert) it is the offset as the evaluation
 * leaves it: the unknown minus ic while the result is held (the analysis
 * does not integrate, or assert is nonzero), the offset of the last
 * accepted point otherwise. For idtmod() it is the unknown minus the value
 * that the call returns. q - r is therefore the result of the call in every
 * evaluation, to the rounding of q. A call site in a conditional statement
 * (its condition cannot change during a simulation) that does not run
 * stores 0 for q and for r, and its node is collapsed.
 *
 * When r changes. r belongs to one eval(), not to a time point: it can
 * change from one iteration to the next as well as from one time point to
 * the next. While an idt(expr, ic, assert) is held, r follows the unknown
 * (the unknown minus ic). For idtmod() r changes by the modulus wherever the
 * unknown passes a wrap, with no reset and no event; q - r is then a
 * sawtooth while q is continuous. A simulator therefore takes r from the
 * eval() that gave q, in every iteration, and does not expect r to stand
 * still between events. Behind a wrap, and behind a reset to an ic of 0,
 * |q - r| is small at two time points in a row, and so is a tolerance that
 * is taken from it, as for any quantity that passes through 0.
 *
 * Where r is. r is a double of its own in the instance data, which eval()
 * writes with the reactive residuals and nowhere else. The one exception
 * is an r that is the unknown itself (idt(expr, 0, assert) with an assert
 * that is always nonzero: the result is 0): its entry is the offset of the
 * reactive residual of the node, q and r being the same double. An entry
 * is the offset of a double member of the instance data, as the offsets of
 * the residuals are: it is aligned as they are and the double lies inside
 * the instance data (instance_size).
 */

/*
 * access(inst, model, id, flags) for a parameter of the model
 * (PARA_KIND_MODEL).
 *
 * A parameter of the model whose default value or range reads a parameter
 * of the instance or a hierarchical system parameter ($mfactor, $xposition
 * and the like), directly or through other parameters, has a value for
 * each instance: where it is not given for the model, setup_instance()
 * works it out with the parameters as the instance has them. The value is
 * kept for each instance. The descriptor does not say which parameters
 * these are: the simulator asks, as below.
 *
 * - flags without ACCESS_FLAG_INSTANCE: the pointer is to the value of the
 *   model, for every parameter of the model, and with ACCESS_FLAG_SET the
 *   parameter is given for the model (given_flag_model).
 * - ACCESS_FLAG_INSTANCE without ACCESS_FLAG_SET: NULL, unless the value is
 *   kept for each instance. Then the pointer is to the value that this
 *   instance works with: the value given for the model, if one is given,
 *   and what setup_instance() worked out otherwise. It has the
 *   representation of the value of the model: a double, an int32_t or a
 *   char *, and for an array the first of its len elements, which follow
 *   each other. The value is valid after setup_instance() of the instance,
 *   until a parameter changes: the next setup_instance() stores it again.
 *   It is for reading only: the simulator never writes through this
 *   pointer. With inst NULL the answer is NULL for every parameter of the
 *   model: there is no instance to have a value.
 * - ACCESS_FLAG_SET | ACCESS_FLAG_INSTANCE: NULL, and nothing is given. A
 *   parameter of the model is set for the model.
 */

/*
 * The string of an output variable, which access() gives as a char *, may be
 * a text that the library made when the module ran ($swrite and $sformat),
 * or its copy of a text that the simulator gave ($simparam$str).
 * The library owns such a text: it is valid and unchanged for as long as the
 * library is loaded, also when the instance and the model are gone, and the
 * simulator neither frees nor changes it through this pointer. Any other
 * string is what it was before: a literal of the library, or a text that the
 * simulator gave (a string parameter), which stays the simulator's.
 */
typedef struct OsdiDescriptor {
  char *name;

  uint32_t num_nodes;
  uint32_t num_terminals;
  OsdiNode *nodes;

  uint32_t num_jacobian_entries;
  OsdiJacobianEntry *jacobian_entries;

  uint32_t num_collapsible;
  OsdiNodePair *collapsible;
  uint32_t collapsed_offset;

  OsdiNoiseSource *noise_sources;
  uint32_t num_noise_src;

  uint32_t num_params;
  uint32_t num_instance_params;
  uint32_t num_opvars;
  OsdiParamOpvar *param_opvar;

  uint32_t node_mapping_offset;
  uint32_t jacobian_ptr_resist_offset;

  uint32_t num_states;
  uint32_t state_idx_off;

  uint32_t bound_step_offset;

  uint32_t instance_size;
  uint32_t model_size;

  void *(*access)(void *inst, void *model, uint32_t id, uint32_t flags);

  void (*setup_model)(void *handle, void *model, OsdiSimParas *sim_params,
                                     OsdiInitInfo *res);
  void (*setup_instance)(void *handle, void *inst, void *model,
                                     double temperature, uint32_t num_terminals,
                                     OsdiSimParas *sim_params, OsdiInitInfo *res);

  uint32_t (*eval)(void *handle, void *inst, void *model, OsdiSimInfo *info);
  void (*load_noise)(void *inst, void *model, double freq, double *noise_dens);
  void (*load_residual_resist)(void *inst, void* model, double *dst);
  void (*load_residual_react)(void *inst, void* model, double *dst);
  void (*load_limit_rhs_resist)(void *inst, void* model, double *dst);
  void (*load_limit_rhs_react)(void *inst, void* model, double *dst);
  void (*load_spice_rhs_dc)(void *inst, void* model, double *dst,
                  double* prev_solve);
  void (*load_spice_rhs_tran)(void *inst, void* model, double *dst,
                  double* prev_solve, double alpha);
  void (*load_jacobian_resist)(void *inst, void* model);
  void (*load_jacobian_react)(void *inst, void* model, double alpha);
  void (*load_jacobian_tran)(void *inst, void* model, double alpha);
  uint32_t (*given_flag_model)(void *model, uint32_t id);
  uint32_t (*given_flag_instance)(void *inst, uint32_t id);
  uint32_t num_resistive_jacobian_entries;
  uint32_t num_reactive_jacobian_entries;
  void (*write_jacobian_array_resist)(void *inst, void* model, double* destination);
  void (*write_jacobian_array_react)(void *inst, void* model, double* destination);
  uint32_t num_inputs;
  OsdiNodePair* inputs;
  void (*load_jacobian_with_offset_resist)(void *inst, void* model, size_t offset);
  void (*load_jacobian_with_offset_react)(void *inst, void* model, size_t offset);
  uint32_t *unknown_nature;
  uint32_t *residual_nature;
  uint32_t *noise_source_type;
  void (*load_noise_params)(void *inst, void *model, double *power, double *exponent);
  uint32_t module_flags;
  uint32_t absdelay_count;
  OsdiAbsDelay *absdelays;
  OsdiJacobianValue *jacobian_values;
  void (*accept)(void *inst, void *model, OsdiSimInfo *info);
  uint32_t transition_count;
  OsdiTransition *transitions;
  uint32_t discontinuity_offset;
  uint32_t event_count;
  OsdiEvent *events;
  uint32_t *react_ref_off;
}OsdiDescriptor;

/*
 * Natures and disciplines
 *
 * Natures table: the natures declared in the source in order of appearance,
 * followed by the hidden natures d.potential / d.flow, one for every bound
 * slot of every declared discipline d, in discipline order of appearance
 * (d.potential before d.flow). A hidden nature has the bound nature as its
 * parent and holds the discipline's potential./flow. overrides as its
 * attributes. Disciplines are listed in order of appearance.
 *
 * All indices are resolved indices into the natures table (UINT32_MAX if
 * not given): OsdiNature.parent, .ddt, .idt, OsdiDiscipline.flow, .potential
 * (hidden natures, UINT32_MAX for an unbound slot) and the unknown/residual
 * natures (one index per unknown/residual, UINT32_MAX if it has no nature,
 * e.g. implicit equations). A base nature has parent UINT32_MAX, a hidden
 * nature always has a parent. A parent is not guaranteed to be listed before
 * its children.
 *
 * Only given attributes are listed (nothing inherited). Attribute strings
 * hold the names as written in the source (ddt_nature, idt_nature, discipline
 * potential/flow), even if the corresponding index refers to a hidden nature.
 * The discipline's override sections (num_flow_attr, num_potential_attr)
 * repeat the hidden natures' attributes (kept for compatibility).
 *
 * Inheritance (resolved by the simulator): unset attributes are inherited
 * from the parent. If ddt/idt is not given, the parent's value is used,
 * except when the parent's value is the parent itself: then the value is the
 * nature itself. Units and access are only set by base natures.
 */
typedef struct OsdiNature {
  char *name;
  uint32_t parent;
  uint32_t ddt;
  uint32_t idt;
  uint32_t attr_start;
  uint32_t num_attr;
}OsdiNature;

typedef struct OsdiDiscipline {
  char *name;
  uint32_t flow;
  uint32_t potential;
  uint32_t domain;
  uint32_t attr_start;
  uint32_t num_flow_attr;
  uint32_t num_potential_attr;
  uint32_t num_user_attr;
}OsdiDiscipline;

typedef union OsdiAttributeValue {
  char* string;
  int32_t integer;
  double real;
}OsdiAttributeValue;

typedef struct OsdiAttribute {
  char *name;
  uint32_t value_type;
  OsdiAttributeValue value;
}OsdiAttribute;

