// The few system calls Lua's C library names: the client's Lua only reads tables, so none of them has work to do.
const NOSYS = 52;
const refuse = () => NOSYS;
export const args_get = refuse, args_sizes_get = refuse, environ_get = () => 0, clock_res_get = refuse;
export const fd_close = refuse, fd_fdstat_get = refuse, fd_fdstat_set_flags = refuse, fd_filestat_get = refuse;
export const fd_prestat_get = () => 8, fd_prestat_dir_name = refuse, fd_read = refuse, fd_seek = refuse, fd_write = refuse, fd_renumber = refuse, fd_readdir = refuse;
export const path_open = refuse, path_filestat_get = refuse, path_remove_directory = refuse, path_rename = refuse, path_unlink_file = refuse, path_create_directory = refuse, path_readlink = refuse;
export const poll_oneoff = refuse, sched_yield = () => 0, random_get = refuse;
export const proc_exit = (code) => { throw new Error(`the C library left with ${code}`); };

let memory = null;
export const use = (given) => { memory = given; };
export const environ_sizes_get = (count, size) => {
  const view = new DataView(memory.buffer);
  view.setUint32(count, 0, true);
  view.setUint32(size, 0, true);
  return 0;
};
export const clock_time_get = (clock, _precision, at) => {
  const now = clock === 0 ? Date.now() : performance.now();
  new DataView(memory.buffer).setBigUint64(at, BigInt(Math.round(now * 1e6)), true);
  return 0;
};
