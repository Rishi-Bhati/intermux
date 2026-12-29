package ipc

// EnginePipeName is the one pipe the InterMuxEngine service serves for every
// signed-in user. The engine checks each request's caller SID itself. Under
// this prefix Windows lets only administrators and SYSTEM make a pipe.
const EnginePipeName = `\\.\pipe\ProtectedPrefix\Administrators\InterMux\engine`

// EnginePipeClientAccess is what Authenticated Users get on the engine pipe:
// FILE_GENERIC_READ | FILE_WRITE_DATA | FILE_WRITE_ATTRIBUTES (0x0012018b).
// It deliberately leaves out FILE_APPEND_DATA, which on a pipe means
// FILE_CREATE_PIPE_INSTANCE, so a user can't open a rogue server instance of
// the engine pipe. Clients must open the pipe with exactly these rights, not
// GENERIC_WRITE.
const EnginePipeClientAccess uint32 = 0x0012018b

// EnginePipeSDDL: SYSTEM and Administrators full; Authenticated Users read
// and write data only. Protected, so nothing is inherited. The owner is
// written out because the window, the tray and setup look at it before they
// send anything.
const EnginePipeSDDL = "O:BAD:P(A;;GA;;;SY)(A;;GA;;;BA)(A;;0x12018b;;;AU)"
