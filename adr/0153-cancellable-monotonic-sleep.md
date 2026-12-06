# ADR 0153: Cancellable monotonic sleep

Status: first X3.18 implementation under D191. Runtime ABI 0.46.0.

## Scope

Programs need a delay that cooperates with the existing task scheduler. An
async function can wait without occupying the managed worker.

```text
await std.time.sleep(delay_ms: Int) -> Result<Unit, TaskError> effects [Clock, Task]
```

The intrinsic is accepted only as the direct operand of `await` in an async
function. It requires the existing declared Clock and Task effects. Clock has
no separate manifest capability under ADR 0023.

## Scheduling and errors

A zero delay returns `Ok(())`. A negative delay or a deadline outside the
monotonic clock's representable range returns `InvalidTimeout`. For a positive
delay, the first poll arms a wake in the timer table from a monotonic
`Instant`. The timer limit returns `Limit`. At expiry the timer task completes
and the waiter resumes through the existing result handoff.

Tasks remain subject to the runtime's existing task admission limit.
Cancellation follows structured ownership and removes the timer with the
task. The existing `task.timeout` can cancel a sleeper after it parks.
Clock reads and wakeup are independent of civil time. Scheduler and host
latency can extend a delay.

The compiler imports `scatto_rt_time_sleep(i64) -> i64` and awaits the returned
runtime task handle through the checked frame destination. The sleeping task
does not block an OS worker or create a thread. The scheduler's existing idle
park waits for the earliest pending timer. Initial production scope is N=1.

## Alternatives and consequences

Blocking inside the call would prevent other tasks from making progress.
Periodic polling would add CPU work and complicate cancellation. Timer-table
registration uses the existing bounded scheduler primitive and cleanup path.

## Migration and verification

Existing code needs no source migration. Verify the effect and await-only
checks, zero and negative delays, positive monotonic execution, and
cancellation of a parked timer followed by another successful delay. Record
runtime tests, native CLI coverage and the combined workspace gates in STATUS.
