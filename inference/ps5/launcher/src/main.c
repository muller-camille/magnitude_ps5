// Magnitude's home-screen title (inference/ps5/README.md, "Launch from the home screen").
//
// The inference service is a payload, not a title. This title starts it through the console's
// shell server (shsrv), which runs a program from disk and leaves it running once the session
// ends, or, without shsrv, by handing its ELF to an ELF loader. It then waits until the service
// answers on its port and says so in a notification. A service that already answers is not
// started again. Started without arguments, the service serves the installation in
// /data/Magnitude with its settings there. The title itself cannot quit (catchReturnFromMain):
// the PS button returns to the home screen, and the service runs on when the title is closed.

#include <arpa/inet.h>
#include <errno.h>
#include <fcntl.h>
#include <netinet/in.h>
#include <stddef.h>
#include <stdint.h>
#include <stdio.h>
#include <string.h>
#include <sys/socket.h>
#include <sys/time.h>
#include <unistd.h>

#define SERVICE_ELF "/data/Magnitude/bin/magnitude-inference.elf"
#define SERVICE_PORT 8080
// How long the service may take to answer once started: loading 300 MB and opening the
// installation take seconds, not minutes.
#define START_SECONDS 90

// The console's shell server, and its ELF loaders: elfldr, then HyperHEN's own.
#define SHELL_PORT 2323
static const uint16_t LOADER_PORTS[] = {9021, 9020};

// libkernel's notification request: a message under 45 reserved bytes.
struct notification {
    char reserved[45];
    char message[3075];
};
int sceKernelSendNotificationRequest(int device, struct notification *request, size_t size, int blocking);
int sceKernelUsleep(unsigned int microseconds);
int sceKernelDebugOutText(int channel, const char *text);
int sceSystemServiceHideSplashScreen(void);

// `line` to the kernel log (klogsrv), where a run can be followed from a PC.
static void klog(const char *line) {
    char text[256];
    snprintf(text, sizeof text, "[magnitude-launcher] %s\n", line);
    (void)sceKernelDebugOutText(0, text);
}

// `message` on screen, and in the kernel log.
static void notify(const char *message) {
    struct notification request;
    memset(&request, 0, sizeof request);
    strncpy(request.message, message, sizeof request.message - 1);
    (void)sceKernelSendNotificationRequest(0, &request, sizeof request, 0);
    klog(message);
}

// Called by the title's start code when main returns, before exit (PS5_Vulkan's app_crt.cpp). A
// title may not make the exit system call: libkernel raises SIGSYS, which the console reports as
// a crash. So the title stays open, idle, until it is closed from the PS menu; the service it
// started is a process of its own and runs on.
void catchReturnFromMain(int status) {
    char line[96];
    snprintf(line, sizeof line, "main returned %d; closed from the PS menu", status);
    klog(line);
    (void)sceSystemServiceHideSplashScreen();
    for (;;) {
        sceKernelUsleep(60 * 1000 * 1000);
    }
}

// A connection to `port` on this console, or -1.
static int connect_local(uint16_t port) {
    int socket_fd = socket(AF_INET, SOCK_STREAM, 0);
    if (socket_fd < 0) {
        return -1;
    }
    struct sockaddr_in address;
    memset(&address, 0, sizeof address);
    address.sin_family = AF_INET;
    address.sin_port = htons(port);
    address.sin_addr.s_addr = htonl(INADDR_LOOPBACK);
    if (connect(socket_fd, (struct sockaddr *)&address, sizeof address) != 0) {
        close(socket_fd);
        return -1;
    }
    return socket_fd;
}

// Whether something answers on `port` on this console.
static int answers(uint16_t port) {
    int socket_fd = connect_local(port);
    if (socket_fd < 0) {
        return 0;
    }
    close(socket_fd);
    return 1;
}

// `length` bytes of `data` to `socket_fd`, or -1.
static int send_all(int socket_fd, const char *data, size_t length) {
    while (length > 0) {
        ssize_t sent = send(socket_fd, data, length, 0);
        if (sent <= 0) {
            return -1;
        }
        data += sent;
        length -= (size_t)sent;
    }
    return 0;
}

// The service started by typing its path into shsrv, which runs it: the open session, or -1
// without shsrv. The caller closes the session once the service answers: shsrv takes seconds to
// load 300 MB, and a session closed before the program runs takes the start with it. Once it
// runs, the program outlives the session (re-parented to init).
static int start_through_shell(void) {
    int shell = connect_local(SHELL_PORT);
    if (shell < 0) {
        klog("no shell server on port 2323");
        return -1;
    }
    // Sockets ignore O_NONBLOCK on this console; a receive timeout bounds the wait.
    struct timeval timeout = {.tv_sec = 5, .tv_usec = 0};
    (void)setsockopt(shell, SOL_SOCKET, SO_RCVTIMEO, &timeout, sizeof timeout);
    // Commands are taken after the greeting, at the first prompt ("/$ ").
    char text[4096];
    size_t held = 0;
    int prompted = 0;
    while (!prompted && held < sizeof text - 1) {
        ssize_t received = recv(shell, text + held, sizeof text - 1 - held, 0);
        if (received <= 0) {
            break;
        }
        held += (size_t)received;
        text[held] = '\0';
        prompted = strstr(text, "$ ") != NULL;
    }
    static const char command[] = SERVICE_ELF "\r\n";
    if (!prompted || send_all(shell, command, sizeof command - 1) != 0) {
        klog(prompted ? "the shell server took no command" : "the shell server showed no prompt");
        close(shell);
        return -1;
    }
    klog("started through the shell server");
    return shell;
}

// The service's ELF streamed to the first ELF loader that answers, or -1, said in a notification.
// The loader runs what it read once the sender is done; the connection is closed at once, as
// `nc -q0` closes it: a loader left holding one stopped accepting others.
static int start_through_loader(void) {
    int loader = -1;
    for (size_t index = 0; index < sizeof LOADER_PORTS / sizeof *LOADER_PORTS && loader < 0; index++) {
        loader = connect_local(LOADER_PORTS[index]);
    }
    if (loader < 0) {
        notify("Magnitude cannot start: neither the shell server (port 2323) nor an ELF loader (9021, 9020) answers.");
        return -1;
    }
    static char buffer[1 << 20];
    int file = open(SERVICE_ELF, O_RDONLY);
    int failed = file < 0;
    ssize_t count = 0;
    while (!failed && (count = read(file, buffer, sizeof buffer)) > 0) {
        failed = send_all(loader, buffer, (size_t)count) != 0;
    }
    int error = errno;
    if (file >= 0) {
        close(file);
    }
    shutdown(loader, SHUT_WR);
    close(loader);
    if (failed || count < 0) {
        char line[112];
        snprintf(line, sizeof line, "Magnitude cannot start: sending it to the ELF loader failed (errno %d).", error);
        notify(line);
        return -1;
    }
    klog("sent to the ELF loader");
    return 0;
}

int main(void) {
    klog("started");
    if (answers(SERVICE_PORT)) {
        notify("Magnitude is already running, on port 8080.");
        return 0;
    }
    // Opened, not checked with access(), which a title's sandbox refuses outright (EPERM).
    int elf = open(SERVICE_ELF, O_RDONLY);
    if (elf < 0) {
        char line[160];
        snprintf(line, sizeof line, "Magnitude is not installed: %s cannot be read (errno %d).", SERVICE_ELF, errno);
        notify(line);
        return 1;
    }
    close(elf);
    notify("Magnitude is starting...");
    int session = start_through_shell();
    if (session < 0 && start_through_loader() != 0) {
        return 1;
    }
    klog("waiting for port 8080");
    int running = 0;
    for (int second = 0; second < START_SECONDS && !running; second++) {
        running = answers(SERVICE_PORT);
        if (!running) {
            sceKernelUsleep(1000 * 1000);
        }
    }
    if (session >= 0) {
        close(session);
    }
    if (running) {
        notify("Magnitude is running, on port 8080.");
        return 0;
    }
    notify("Magnitude started but does not answer on port 8080: see /data/Magnitude/logs/magnitude.log.");
    return 1;
}
