//! Seeds, prompt, turns, and later the round loop, memory and evolution.

// v0 Task 4
pub mod personas;
pub mod prompt;
// retarget Task 4
pub mod engine;
pub mod rng;
pub mod turn;
// v0 Task 5
pub mod tools;
// v0 Task 6 (v2.1 Task 7: the chair is retired)
pub mod acts; // v3 Task 4
pub mod between; // v4 Task 3
pub mod board; // v4 Task 3
pub mod claims; // v3.2 Task 2
pub mod day;
pub mod envoys; // v3 Task 8
pub mod founding; // v3 Task 9
pub mod jobs; // v3.2 Task 3
pub mod merge; // v4 Task 4
pub mod moves; // v3 Task 7
pub mod newcomer; // v3.1 Task 2
pub mod rules;
pub mod ties; // v4 Task 2
pub mod votes;
pub mod world; // v3.2 Task 4
// v0 Task 7
pub mod memory;
pub mod reflect;
pub mod retrieval;
// v0 Task 8
pub mod philosophy;
// v0 Task 9
pub mod distill;
// v0 Task 10
pub mod birth;
pub mod evolution;
pub mod genes; // v2 Task 3
pub mod genotype; // v2.2 Task 2
pub mod mutation;
pub mod supervisor; // v2 Task 4
pub mod vitality;
// v0 Task 11
pub mod actions;
pub mod human;
pub mod report;
pub mod search;
// v0 Task 12
pub mod export;
// v1 Task 3
pub mod rooms;
// v1 Task 4
pub mod commons;
// v1 Task 7
pub mod audit;
// v1 Task 8
pub mod outbox;
// Chronicler
pub mod chronicle;
// v2.1 Task 2 (v2.1 Task 7: floor.rs is gone)
pub mod grants;
// v2.1 Task 3
pub mod norms;
// v2.1 Task 4
pub mod whispers;
// News from outside
pub mod news;
// v2.1 Task 7
pub mod beat;
// v2.2 Task 5b
pub mod allowance;
// Reply reaches requester; operator broadcast
pub mod delivery;
// v3 Task 2
pub mod society;
pub mod wealth;
